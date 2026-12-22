//! Who is who on WhatsApp: names, the two IDs of one person, group members and pictures.
//!
//! - Names: the phone's address book wins, then the name the person chose (push name), then
//!   their phone number, as in WhatsApp.
//! - One person can appear under two IDs: their phone number (`…@s.whatsapp.net`) and a LID
//!   (`…@lid`), which newer groups use. Every mapping learnt is kept in `wa_alias`, and names
//!   and pictures are copied to both IDs, so a group sender shows the same name as their chat.
//! - Group names, members and pictures are read from WhatsApp at each connection, and
//!   changes arrive as events.

use std::collections::HashSet;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use rusqlite::{OptionalExtension, params};
use wacore::stanza::groups::GroupNotificationAction;
use whatsapp_rust::prelude::{Client, Jid};
use whatsapp_rust::{GroupHierarchy, ProfilePictureRequest, ProfilePictureTarget, ProfilePictureType, SubgroupKind};

use super::{NET, Wa};
use crate::inbox::{Inbox, now_ms};

/// How long a picture lookup stays valid before it is asked again.
const PICTURE_TTL_MS: i64 = 24 * 3600 * 1000;

fn http() -> &'static reqwest::Client {
    static C: OnceLock<reqwest::Client> = OnceLock::new();
    C.get_or_init(|| reqwest::Client::builder().timeout(Duration::from_secs(30)).build().unwrap_or_default())
}

/// IDs whose LID↔phone mapping was already asked this run (asked at most once each), per
/// account (slot).
fn asked() -> &'static Mutex<HashSet<(u32, String)>> {
    static S: OnceLock<Mutex<HashSet<(u32, String)>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(HashSet::new()))
}

/// Reuse the full-size file only for this account, subject and picture revision.
fn full_picture_uri(login: &str, jid: &str, revision: &str) -> String {
    use sha2::{Digest, Sha256};
    let key = Sha256::digest(format!("{login}\0{jid}\0{revision}"));
    format!("mxc://omni.local/wa-full-{key:x}")
}

/// The ID without device part (`123:4@s.whatsapp.net` → `123@s.whatsapp.net`).
fn bare(jid: &str) -> String {
    match jid.split_once('@') {
        Some((user, server)) => format!("{}@{server}", user.split(':').next().unwrap_or(user)),
        None => jid.to_string(),
    }
}

/// The ID without device part, for other modules.
pub(crate) fn bare_jid(jid: &str) -> String {
    bare(jid)
}

/// WhatsApp hides some numbers as `+41∙∙∙∙∙∙∙53`: not a name.
pub(crate) fn real_name(n: &str) -> bool {
    !n.trim().is_empty() && !n.contains('∙')
}

/// WhatsApp answers "429 rate-overlimit" to a burst of group or picture queries, and too many of
/// those put the account at risk. Such queries take turns, one a second, and stop for a while
/// when WhatsApp says to slow down.
struct Gate {
    next: std::time::Instant,
    cool_until: Option<std::time::Instant>,
}

const QUERY_SPACING: Duration = Duration::from_millis(1000);
const COOL_DOWN: Duration = Duration::from_secs(15 * 60);
/// A group's members are read again after this long (changes arrive as events meanwhile).
const GROUP_TTL_MS: i64 = 24 * 3600 * 1000;

fn gate() -> &'static Mutex<Gate> {
    static G: OnceLock<Mutex<Gate>> = OnceLock::new();
    G.get_or_init(|| Mutex::new(Gate { next: std::time::Instant::now(), cool_until: None }))
}

/// Waits for this query's turn; false while WhatsApp asked to slow down (the query is skipped).
async fn turn() -> bool {
    let wait = {
        let mut g = gate().lock().unwrap_or_else(|e| e.into_inner());
        let now = std::time::Instant::now();
        if let Some(c) = g.cool_until {
            if now < c {
                return false;
            }
            g.cool_until = None;
        }
        let at = g.next.max(now);
        g.next = at + QUERY_SPACING;
        at - now
    };
    tokio::time::sleep(wait).await;
    true
}

/// After a failed query: when WhatsApp said to slow down, no more such queries for a while.
fn slowed_down(err: &str) -> bool {
    if !err.contains("429") && !err.contains("rate-overlimit") {
        return false;
    }
    let mut g = gate().lock().unwrap_or_else(|e| e.into_inner());
    if g.cool_until.is_none() {
        log::warn!("whatsapp: asked to slow down; group and picture queries paused for {} min", COOL_DOWN.as_secs() / 60);
    }
    g.cool_until = Some(std::time::Instant::now() + COOL_DOWN);
    true
}

fn cooling() -> bool {
    gate().lock().unwrap_or_else(|e| e.into_inner()).cool_until.is_some_and(|c| std::time::Instant::now() < c)
}

/// Groups whose members' pictures were asked this run, per account (slot).
fn opened() -> &'static Mutex<HashSet<(u32, String)>> {
    static S: OnceLock<Mutex<HashSet<(u32, String)>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(HashSet::new()))
}

/// The WhatsApp ID behind an app user ID (`@whatsapp_123_lid:omni.local` → `123@lid`).
pub(crate) fn jid_of_user(user: &str) -> Option<String> {
    let local = user.strip_prefix("@whatsapp_")?.split(':').next()?;
    if let Some(n) = local.strip_suffix("_lid") {
        return Some(format!("{n}@lid"));
    }
    local.strip_suffix("_s.whatsapp.net").map(|n| format!("{n}@s.whatsapp.net"))
}

pub(crate) fn is_person(jid: &str) -> bool {
    jid.ends_with("@s.whatsapp.net") || jid.ends_with("@lid")
}

/// What each account knows of who is who, one set per account (its slot): the address book,
/// the LID↔phone pairs, the pictures it may see and when its groups were read.
const IDENTITY_TABLES: [(&str, &str); 4] = [
    ("wa_contact", "jid TEXT NOT NULL, name TEXT NOT NULL"),
    ("wa_alias", "jid TEXT NOT NULL, other TEXT NOT NULL"),
    ("wa_picture", "jid TEXT NOT NULL, pic_id TEXT NOT NULL, uri TEXT NOT NULL, checked INTEGER NOT NULL"),
    ("wa_group_read", "jid TEXT NOT NULL, ts INTEGER NOT NULL"),
];

/// A table made again with new columns or key, inside `tx`: the rows kept, with the columns
/// both have (a new column takes its default).
pub(crate) fn rebuild_table(tx: &rusqlite::Transaction, table: &str, columns: &str) -> rusqlite::Result<()> {
    tx.execute_batch(&format!("DROP TABLE IF EXISTS {table}_old; ALTER TABLE {table} RENAME TO {table}_old; CREATE TABLE {table} ({columns});"))?;
    let names: Vec<String> = {
        let mut st = tx.prepare(&format!("SELECT name FROM pragma_table_info('{table}_old') WHERE name IN (SELECT name FROM pragma_table_info('{table}'))"))?;
        st.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?
    };
    let names = names.join(", ");
    tx.execute_batch(&format!("INSERT OR IGNORE INTO {table} ({names}) SELECT {names} FROM {table}_old; DROP TABLE {table}_old;"))
}

/// Makes the identity tables, per account. Older versions kept one set for every account: its
/// rows become the first account's (slot 0, the one that always existed). The LID↔phone pairs
/// are facts WhatsApp gives every account alike: the other accounts keep them too, and they
/// read their own address book again (it was mixed into the first one's).
pub(crate) fn init_identity_tables(db: &mut rusqlite::Connection) -> rusqlite::Result<()> {
    let tx = db.transaction()?;
    let mut migrated = false;
    for (table, columns) in IDENTITY_TABLES {
        let columns = format!("slot INTEGER NOT NULL DEFAULT 0, {columns}, PRIMARY KEY (slot, jid)");
        let exists: bool = tx.query_row("SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type='table' AND name=?)", [table], |r| r.get(0))?;
        let has_slot: bool = tx.query_row(&format!("SELECT EXISTS (SELECT 1 FROM pragma_table_info('{table}') WHERE name='slot')"), [], |r| r.get(0))?;
        if exists && !has_slot {
            rebuild_table(&tx, table, &columns)?;
            migrated = true;
        } else {
            tx.execute_batch(&format!("CREATE TABLE IF NOT EXISTS {table} ({columns});"))?;
        }
    }
    if migrated {
        let slots: String = tx.query_row("SELECT value FROM setting WHERE key='slots.whatsapp'", [], |r| r.get(0)).optional()?.unwrap_or_default();
        for n in slots.split(',').filter_map(|n| n.trim().parse::<u32>().ok()).filter(|n| *n != 0) {
            tx.execute("INSERT OR IGNORE INTO wa_alias (slot, jid, other) SELECT ?, jid, other FROM wa_alias WHERE slot=0", [n])?;
            tx.execute("DELETE FROM setting WHERE key=?", [crate::accounts::slot_key("wa", n, "contacts_synced")])?;
        }
    }
    tx.commit()
}

impl Wa {
    pub(crate) fn init_identity(&self) {
        let mut db = self.inbox.db();
        if let Err(e) = init_identity_tables(&mut db) {
            log::warn!("whatsapp: making the identity tables failed: {e}");
        }
        drop(db);
        let login = self.me().unwrap_or_default();
        if login.is_empty() {
            return;
        }
        // Older versions named group members with their push name, per group: that name hid
        // the address book's. The person's profile names them now. Only this account's chats:
        // another account's members may carry its own address book's names (see `force_name`).
        let _ = self.inbox.db().execute(
            "UPDATE member SET displayname='' WHERE displayname<>'' AND user_id LIKE '@whatsapp\\_%' ESCAPE '\\'
               AND room_id IN (SELECT room_id FROM room WHERE network=?1 AND login_id=?2)
               AND EXISTS (SELECT 1 FROM profile p WHERE p.user_id=member.user_id AND p.displayname<>'')",
            params![NET, login],
        );
        self.scope_names();
    }

    /// With several accounts, each one's address-book names go to its own chats' members, and
    /// leave the profiles (shared by every account) they were on while it was the only one.
    pub(crate) fn scope_names(&self) {
        if self.only_account() {
            return;
        }
        let mut db = self.inbox.db();
        let done = db.transaction().and_then(|tx| {
            // The names under both IDs of a person, with the account's number and their phone.
            tx.execute_batch("DROP TABLE IF EXISTS temp.wa_named; CREATE TEMP TABLE wa_named (login TEXT, user_id TEXT, name TEXT, phone TEXT)")?;
            let rows: Vec<(u32, String, String, Option<String>)> = tx
                .prepare("SELECT c.slot, c.jid, c.name, a.other FROM wa_contact c LEFT JOIN wa_alias a ON a.slot=c.slot AND a.jid=c.jid WHERE c.name<>''")?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
                .collect::<Result<_, _>>()?;
            let mut logins = std::collections::HashMap::new();
            {
                let mut put = tx.prepare("INSERT INTO wa_named VALUES (?,?,?,?)")?;
                for (slot, jid, name, other) in rows {
                    let login = logins.entry(slot).or_insert_with(|| {
                        tx.query_row("SELECT value FROM setting WHERE key=?", [crate::accounts::slot_key("wa", slot, "me")], |r| r.get::<_, String>(0)).unwrap_or_default()
                    });
                    let ids: Vec<&String> = std::iter::once(&jid).chain(&other).collect();
                    let phone = ids.iter().find_map(|j| j.strip_suffix("@s.whatsapp.net")).map(|n| format!("+{n}")).unwrap_or_default();
                    for j in ids {
                        put.execute(params![&*login, Inbox::user_id(NET, j), name, phone])?;
                    }
                }
            }
            tx.execute_batch("CREATE INDEX temp.wa_named_user ON wa_named (user_id, login)")?;
            tx.execute(
                "UPDATE member SET displayname=(SELECT n.name FROM wa_named n JOIN room r ON r.login_id=n.login WHERE n.user_id=member.user_id AND r.room_id=member.room_id LIMIT 1)
                 WHERE EXISTS (SELECT 1 FROM wa_named n JOIN room r ON r.login_id=n.login WHERE n.user_id=member.user_id AND r.room_id=member.room_id AND r.network=?1)",
                [NET],
            )?;
            tx.execute(
                "UPDATE profile SET displayname=(SELECT n.phone FROM wa_named n WHERE n.user_id=profile.user_id AND n.name=profile.displayname LIMIT 1)
                 WHERE EXISTS (SELECT 1 FROM wa_named n WHERE n.user_id=profile.user_id AND n.name=profile.displayname)",
                [],
            )?;
            tx.execute_batch("DROP TABLE temp.wa_named")?;
            tx.commit()
        });
        if let Err(e) = done {
            log::warn!("whatsapp: keeping each account's names apart failed: {e}");
        }
    }

    /// No other WhatsApp account is linked or has chats here: a person's shared profile row may
    /// carry this account's address-book name. With another account, that private name would
    /// show in the other account's groups, so it stays on this account's own chats instead.
    fn only_account(&self) -> bool {
        let (login, key) = (self.login(), self.skey("me"));
        !self
            .inbox
            .db()
            .query_row(
                "SELECT EXISTS (SELECT 1 FROM room WHERE network=?1 AND login_id NOT IN ('', ?2))
                     OR EXISTS (SELECT 1 FROM setting WHERE (key='wa.me' OR key GLOB 'wa#*.me') AND key<>?3 AND value<>'')",
                params![NET, login, key],
                |r| r.get::<_, bool>(0),
            )
            .unwrap_or(false)
    }

    /// Names `user` as a member of this account's chats (`room`: only that one).
    fn name_member_here(&self, user: &str, name: &str, room: Option<&str>) {
        let login = self.login();
        let _ = self.inbox.db().execute(
            "UPDATE member SET displayname=?1 WHERE user_id=?2 AND (?5 IS NULL OR room_id=?5)
               AND room_id IN (SELECT room_id FROM room WHERE network=?3 AND login_id=?4)",
            params![name, user, NET, login, room],
        );
    }

    /// A person just listed as a member of one of this account's groups: with several accounts,
    /// they take this account's address-book name there (the shared profile doesn't carry it).
    fn member_contact_name(&self, room: &str, jid: &str) {
        if self.only_account() {
            return;
        }
        if let Some(name) = self.contact_of(jid) {
            for j in self.with_alias(jid) {
                self.name_member_here(&Inbox::user_id(NET, &j), &name, Some(room));
            }
        }
    }

    /// Forgets what this account knew of who is who (logged out, or another account now in its
    /// slot): the next account in the slot starts afresh and reads its own address book.
    pub(crate) fn forget_identity(&self) {
        {
            let db = self.inbox.db();
            for (table, _) in IDENTITY_TABLES {
                let _ = db.execute(&format!("DELETE FROM {table} WHERE slot=?"), [self.slot]);
            }
            for key in ["contacts_synced", "phone_replayed", "favorites"] {
                let _ = db.execute("DELETE FROM setting WHERE key=?", [self.skey(key)]);
            }
        }
        self.forget_stars();
        asked().lock().unwrap_or_else(|e| e.into_inner()).retain(|(s, _)| *s != self.slot);
        opened().lock().unwrap_or_else(|e| e.into_inner()).retain(|(s, _)| *s != self.slot);
    }

    /// The other ID of a person (LID for a phone number, and the reverse), when known.
    pub(crate) fn alias(&self, jid: &str) -> Option<String> {
        self.inbox
            .db()
            .query_row("SELECT other FROM wa_alias WHERE slot=? AND jid=?", params![self.slot, bare(jid)], |r| r.get(0))
            .optional()
            .ok()
            .flatten()
    }

    /// Whether `sender` (the user, when `from_me`) may delete or edit the message `target` of
    /// `room`: its author only, and for a deletion in a group a group admin too. WhatsApp
    /// checks this on its side; a client made to say otherwise is not believed here.
    pub(crate) fn may_change(&self, room: &str, target: &str, sender: &str, from_me: bool, group: bool, delete: bool) -> bool {
        let group_delete = group && delete;
        let Some(author) = self.inbox.author_of(room, target) else { return false };
        if from_me {
            // The user's other devices: their own messages, or someone's deleted as an admin.
            return author.is_none() || group_delete;
        }
        let me_too = |a: &str| {
            let (a, s) = (bare(a), bare(sender));
            a == s || self.alias(&a).as_deref() == Some(s.as_str())
        };
        match author {
            // Older rows without their sender: in a DM only the other person writes.
            Some(a) if a.is_empty() => !group,
            Some(a) if me_too(&a) => true,
            _ => group_delete && self.is_admin(room, sender),
        }
    }

    /// Whether someone is an admin of a group chat (as last read from the group).
    fn is_admin(&self, room: &str, jid: &str) -> bool {
        let admins: Vec<String> = self.inbox.setting(&format!("wa.admins.{room}")).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        self.with_alias(jid).iter().any(|j| admins.contains(j))
    }

    fn with_alias(&self, jid: &str) -> Vec<String> {
        let jid = bare(jid);
        let mut v = vec![jid.clone()];
        v.extend(self.alias(&jid));
        v
    }

    /// The address-book name of a person, under either of their IDs.
    fn contact_of(&self, jid: &str) -> Option<String> {
        // The IDs first: `alias` takes the database itself (its lock is not reentrant).
        let ids = self.with_alias(jid);
        let db = self.inbox.db();
        ids.into_iter()
            .find_map(|j| db.query_row("SELECT name FROM wa_contact WHERE slot=? AND jid=?", params![self.slot, j], |r| r.get::<_, String>(0)).optional().ok().flatten())
            .filter(|n| !n.is_empty())
    }

    /// The name a DM chat should carry: the address book's, else the one given.
    pub(crate) fn best_name(&self, jid: &str, push: &str) -> String {
        if bare(jid) == "0@s.whatsapp.net" {
            return "WhatsApp".into(); // WhatsApp's own announcements
        }
        self.contact_of(jid).unwrap_or_else(|| if real_name(push) { push.to_string() } else { String::new() })
    }

    /// Learns that a LID and a phone number are the same person; copies what is known about
    /// one to the other.
    pub(crate) fn link(&self, a: &str, b: &str) {
        let (a, b) = (bare(a), bare(b));
        if a == b || !is_person(&a) || !is_person(&b) {
            return;
        }
        let (lid, pn) = if a.ends_with("@lid") { (a, b) } else { (b, a) };
        if !lid.ends_with("@lid") || !pn.ends_with("@s.whatsapp.net") {
            return;
        }
        if self.alias(&lid).as_deref() == Some(pn.as_str()) && self.alias(&pn).as_deref() == Some(lid.as_str()) {
            return;
        }
        {
            // A number given to someone else (or a LID seen with another number) leaves no link
            // behind: an old pair half-replaced would tie two people together and merge their chats.
            let mut db = self.inbox.db();
            let done = db.transaction().and_then(|tx| {
                tx.execute("DELETE FROM wa_alias WHERE slot=?3 AND (jid IN (?1,?2) OR other IN (?1,?2))", params![lid, pn, self.slot])?;
                tx.execute("INSERT INTO wa_alias (slot, jid, other) VALUES (?3,?1,?2), (?3,?2,?1)", params![lid, pn, self.slot])?;
                tx.commit()
            });
            if let Err(e) = done {
                log::warn!("whatsapp: keeping a LID link failed: {e}");
                return;
            }
        }
        // Whichever side has a name or picture gives it to the other.
        let (ul, up) = (Inbox::user_id(NET, &lid), Inbox::user_id(NET, &pn));
        let profile = |u: &str| -> (String, String) {
            self.inbox.db().query_row("SELECT displayname, avatar FROM profile WHERE user_id=?", [u], |r| Ok((r.get(0)?, r.get(1)?))).unwrap_or_default()
        };
        let ((nl, al), (np, ap)) = (profile(&ul), profile(&up));
        let phone = format!("+{}", pn.split('@').next().unwrap_or_default());
        let real = |n: &str| !n.is_empty() && n != phone;
        let contact = self.contact_of(&pn);
        let private = contact.is_some();
        let name = contact.or_else(|| [np.clone(), nl.clone()].into_iter().find(|n| real(n))).unwrap_or(phone);
        for (u, n, a) in [(&ul, &nl, &al), (&up, &np, &ap)] {
            if *n != name || private {
                self.force_name(u, &name, private);
            }
            let other = if a.is_empty() { if u == &ul { &ap } else { &al } } else { a };
            if a.is_empty() && !other.is_empty() {
                self.inbox.set_profile(u, "", other);
            }
        }
        // A DM chat under the LID gets the person's name.
        self.name_dm_rooms(&lid, &name);
        self.name_dm_rooms(&pn, &name);
        self.merge_alias_rooms(&lid, &pn);
    }

    /// A person's two chats, one under the phone number and one under the LID, made one: the
    /// LID's goes into the phone number's.
    fn merge_alias_rooms(&self, lid: &str, pn: &str) {
        let (Some(src), Some(dst)) = (self.room_of(lid), self.room_of(pn)) else { return };
        // Both found under this account; checked again, as a merge can't be undone.
        let account = |r: &str| self.inbox.portal(r).map(|(net, login, _)| (net, login));
        if account(&src).is_none() || account(&src) != account(&dst) {
            return;
        }
        if self.inbox.is_dm(&src) && self.inbox.is_dm(&dst) && self.inbox.merge_rooms(&src, &dst) {
            log::info!("whatsapp: a person's two chats merged");
        }
    }

    /// Chats of one person under both IDs, made before the two were known together: merged.
    fn merge_alias_duplicates(&self) {
        let pairs: Vec<(String, String)> = {
            let db = self.inbox.db();
            // Only pairs that agree both ways (an older version could leave a half-replaced one).
            let Ok(mut st) = db.prepare(
                "SELECT a.jid, a.other FROM wa_alias a JOIN wa_alias b ON b.slot=a.slot AND b.jid=a.other AND b.other=a.jid
                 WHERE a.slot=? AND a.jid LIKE '%@lid'",
            ) else {
                return;
            };
            st.query_map([self.slot], |r| Ok((r.get(0)?, r.get(1)?))).map(|r| r.flatten().collect()).unwrap_or_default()
        };
        for (lid, pn) in pairs {
            self.merge_alias_rooms(&lid, &pn);
        }
    }

    /// Names a person. `private`: the name comes from this account's address book, which the
    /// profile row (shared by every account) only carries when this is the only account.
    fn force_name(&self, user: &str, name: &str, private: bool) {
        if private && !self.only_account() {
            self.name_member_here(user, name, None);
            return;
        }
        let _ = self.inbox.db().execute(
            "INSERT INTO profile (user_id, displayname, avatar) VALUES (?,?,'') ON CONFLICT (user_id) DO UPDATE SET displayname=excluded.displayname",
            params![user, name],
        );
        // A name kept per group (older versions stored the push name there) would hide this one:
        // the app shows a member's own name first. Only in this account's chats: another
        // account's members keep the names its own address book gives them.
        let login = self.login();
        let _ = self.inbox.db().execute(
            "UPDATE member SET displayname='' WHERE user_id=?1 AND displayname<>''
               AND room_id IN (SELECT room_id FROM room WHERE network=?2 AND login_id=?3)",
            params![user, NET, login],
        );
    }

    fn name_dm_rooms(&self, jid: &str, name: &str) {
        if name.is_empty() {
            return;
        }
        let login = self.login();
        let rooms: Vec<String> = {
            let db = self.inbox.db();
            let mut st = match db.prepare("SELECT room_id FROM room WHERE network=? AND login_id=? AND is_dm=1 AND portal_id=?") {
                Ok(s) => s,
                Err(_) => return,
            };
            st.query_map(params![NET, login, jid], |r| r.get(0)).map(|r| r.flatten().collect()).unwrap_or_default()
        };
        for room in rooms {
            self.inbox.set_room_field(&room, "name", name);
        }
    }

    /// A name from the phone's address book (app-state sync): wins over everything else.
    pub(crate) fn contact_name(&self, jid: &str, name: &str) {
        let jid = bare(jid);
        if !real_name(name) || !is_person(&jid) {
            return;
        }
        if let Some(seen) = self.lock().replayed.as_mut() {
            seen.insert(jid.clone());
        }
        let _ = self.inbox.db().execute(
            "INSERT INTO wa_contact (slot, jid, name) VALUES (?,?,?) ON CONFLICT (slot, jid) DO UPDATE SET name=excluded.name",
            params![self.slot, jid, name],
        );
        for j in self.with_alias(&jid) {
            self.force_name(&Inbox::user_id(NET, &j), name, true);
            self.name_dm_rooms(&j, name);
        }
    }

    /// A contact deleted from the phone's address book: no longer one here (nor in the status
    /// audience, wa/manage.rs), and no longer shown under that name.
    pub(crate) fn contact_removed(&self, jid: &str) {
        let ids = self.with_alias(jid);
        let Some(name) = self.contact_of(jid) else { return };
        let phone = ids.iter().find_map(|j| j.strip_suffix("@s.whatsapp.net")).map(|n| format!("+{n}")).unwrap_or_default();
        for j in &ids {
            let user = Inbox::user_id(NET, j);
            {
                let db = self.inbox.db();
                let _ = db.execute("DELETE FROM wa_contact WHERE slot=? AND jid=?", params![self.slot, j]);
                let _ = db.execute("UPDATE profile SET displayname=? WHERE user_id=? AND displayname=?", params![phone, user, name]);
            }
            self.name_member_here(&user, "", None);
            self.name_dm_rooms(j, &phone);
        }
    }

    /// The name a person chose for themselves: used when the address book has none.
    pub(crate) fn push_name(&self, jid: &str, name: &str) {
        let jid = bare(jid);
        if !real_name(name) || !is_person(&jid) || self.contact_of(&jid).is_some() {
            return;
        }
        for j in self.with_alias(&jid) {
            self.force_name(&Inbox::user_id(NET, &j), name, false);
        }
    }

    /// When nothing names a person yet: their phone number (never a LID's meaningless digits).
    fn phone_fallback(&self, jid: &str) {
        let jid = bare(jid);
        let pn = if jid.ends_with("@s.whatsapp.net") { Some(jid.clone()) } else { self.alias(&jid) };
        let Some(pn) = pn else { return };
        let phone = format!("+{}", pn.split('@').next().unwrap_or_default());
        for j in [jid.clone(), pn.clone()] {
            let _ = self.inbox.db().execute(
                "INSERT INTO profile (user_id, displayname, avatar) VALUES (?,?,'') ON CONFLICT (user_id) DO UPDATE SET displayname=excluded.displayname WHERE displayname=''",
                params![Inbox::user_id(NET, &j), phone],
            );
        }
    }

    /// A sender seen in a chat: makes sure they have a name (asks WhatsApp for the phone
    /// number behind a LID once) and, in a group, that they are listed as a member.
    pub(crate) fn sender_seen(&self, room: &str, jid: &str, group: bool) {
        let jid = bare(jid);
        if !is_person(&jid) {
            return;
        }
        if group {
            self.inbox.set_member(room, &Inbox::user_id(NET, &jid), "", "");
            self.member_contact_name(room, &jid);
        }
        if self.alias(&jid).is_some() || !asked().lock().unwrap_or_else(|e| e.into_inner()).insert((self.slot, jid.clone())) {
            self.phone_fallback(&jid);
            return;
        }
        let Ok(client) = self.client() else { return };
        let wa = self.clone();
        tokio::spawn(async move {
            if let Ok(j) = jid.parse::<Jid>()
                && let Ok(Some(e)) = client.get_lid_pn_entry(&j).await {
                    wa.link(&format!("{}@lid", e.lid), &format!("{}@s.whatsapp.net", e.phone_number));
                }
            wa.phone_fallback(&jid);
            if jid.ends_with("@lid") || jid.ends_with("@s.whatsapp.net") {
                wa.picture(&client, &jid, false).await;
            }
        });
    }

    // ---- Pictures ----

    /// Resolve an avatar tap within its conversation. Never interpret an arbitrary
    /// user supplied by the UI as a phone number.
    pub(crate) fn photo_target(&self, room: &str, portal: &str, user: &str) -> Option<String> {
        if user.is_empty() {
            return (is_person(portal) || portal.ends_with("@g.us")).then(|| bare(portal));
        }
        let jid = jid_of_user(user)?;
        let joined: bool = self.inbox.db().query_row(
            "SELECT EXISTS(SELECT 1 FROM member WHERE room_id=? AND user_id=? AND membership='join')",
            params![room, user], |r| r.get(0),
        ).ok()?;
        joined.then_some(jid)
    }

    /// The preview and full image can share a picture ID. Ask for Full unconditionally
    /// so WhatsApp checks authorization and never returns Unchanged for a preview.
    pub(crate) async fn full_picture(&self, jid: &str, portal: &str) -> Option<String> {
        let client = self.client().ok()?;
        let login = self.me()?;
        let j = jid.parse::<Jid>().ok()?;
        let group = jid.ends_with("@g.us");
        let common = if !group && portal.ends_with("@g.us") { portal.parse::<Jid>().ok() } else { None };
        let lookup = self.lookup_picture(&client, &j, group, ProfilePictureType::Full, None, common.as_ref()).await?;
        let pic = lookup.map_err(|e| slowed_down(&e)).ok()?.into_found()?;
        if !pic.url.starts_with("https://") || self.me().as_ref() != Some(&login) {
            return None;
        }
        let uri = full_picture_uri(&login, jid, if pic.id.is_empty() { &pic.url } else { &pic.id });
        if self.inbox.media_file(&uri).is_some() {
            return Some(uri);
        }
        let mut response = http().get(&pic.url).send().await.ok()?.error_for_status().ok()?;
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.ok()? {
            if bytes.len() + chunk.len() > 8 * 1024 * 1024 {
                return None;
            }
            bytes.extend_from_slice(&chunk);
        }
        if bytes.is_empty() || self.me().as_ref() != Some(&login) {
            return None;
        }
        self.inbox.save_media(&uri, &bytes, "image/jpeg", "avatar.jpg").ok().map(|(u, _)| u)
    }

    /// Reads a person's or group's picture from WhatsApp (at most once a day unless `force`)
    /// and puts it on their profile and chat.
    ///
    /// A picture known already is put on chats made since (a chat opened with someone met in a
    /// group, a LID chat of a known number). WhatsApp answers "not authorized" to a linked device
    /// whose privacy token for that person has expired: the picture known stays, and someone who
    /// isn't a contact is asked about again through a group in common. Only "no picture" takes it
    /// away. A picture whose file is gone is downloaded again.
    pub(crate) async fn picture(&self, client: &Arc<Client>, jid: &str, force: bool) {
        let jid = bare(jid);
        let known: Option<(String, String, i64)> = self
            .inbox
            .db()
            .query_row("SELECT pic_id, uri, checked FROM wa_picture WHERE slot=? AND jid=?", params![self.slot, jid], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .optional()
            .ok()
            .flatten();
        let old_uri = known.as_ref().map(|k| k.1.clone()).unwrap_or_default();
        let file_gone = !old_uri.is_empty() && self.inbox.media_file(&old_uri).is_none();
        if !old_uri.is_empty() && !file_gone {
            self.put_picture(&jid, &old_uri);
        }
        if !force && !file_gone && known.as_ref().is_some_and(|k| now_ms() - k.2 < PICTURE_TTL_MS) {
            return;
        }
        let Ok(j) = jid.parse::<Jid>() else { return };
        let group = jid.ends_with("@g.us");
        let old_id = known.as_ref().map(|k| k.0.clone()).filter(|id| !id.is_empty() && !force && !file_gone);
        let mut found = self.lookup_picture(client, &j, group, ProfilePictureType::Preview, old_id.as_deref(), None).await;
        use whatsapp_rust::ProfilePictureLookup as L;
        if matches!(found, Some(Ok(L::NotAuthorized)))
            && !group
            && let Some(common) = self.common_group(&jid).and_then(|g| g.parse::<Jid>().ok())
        {
            found = self.lookup_picture(client, &j, false, ProfilePictureType::Preview, old_id.as_deref(), Some(&common)).await;
        }
        let found = match found {
            None => return,
            Some(Ok(r)) => r,
            Some(Err(e)) => {
                if slowed_down(&e) {
                    return; // asked again later, not tomorrow
                }
                log::warn!("whatsapp: picture lookup failed: {e}");
                // Not asked again before tomorrow.
                let _ = self.inbox.db().execute(
                    "INSERT INTO wa_picture (slot, jid, pic_id, uri, checked) VALUES (?, ?, '', '', ?) ON CONFLICT (slot, jid) DO UPDATE SET checked=excluded.checked",
                    params![self.slot, jid, now_ms()],
                );
                return;
            }
        };
        let (pic_id, uri) = match found {
            L::Unchanged => {
                let _ = self.inbox.db().execute("UPDATE wa_picture SET checked=? WHERE slot=? AND jid=?", params![now_ms(), self.slot, jid]);
                return;
            }
            // Not allowed to see it (now): what was seen stays.
            L::NotAuthorized if !old_uri.is_empty() && !file_gone => {
                let _ = self.inbox.db().execute("UPDATE wa_picture SET checked=? WHERE slot=? AND jid=?", params![now_ms(), self.slot, jid]);
                return;
            }
            L::NotFound | L::NotAuthorized => (String::new(), String::new()),
            L::Found(p) => {
                let bytes = match http().get(&p.url).send().await {
                    Ok(r) if r.status().is_success() => r.bytes().await.ok(),
                    Ok(r) => {
                        log::warn!("whatsapp: picture download: HTTP {}", r.status());
                        None
                    }
                    Err(e) => {
                        log::warn!("whatsapp: picture download: {e}");
                        None
                    }
                };
                let Some(bytes) = bytes.filter(|b| !b.is_empty()) else { return };
                match self.inbox.save_media("", &bytes, "image/jpeg", "avatar.jpg") {
                    Ok((uri, _)) => (p.id, uri),
                    Err(_) => return,
                }
            }
            _ => return,
        };
        let _ = self.inbox.db().execute(
            "INSERT INTO wa_picture (slot, jid, pic_id, uri, checked) VALUES (?,?,?,?,?)
             ON CONFLICT (slot, jid) DO UPDATE SET pic_id=excluded.pic_id, uri=excluded.uri, checked=excluded.checked",
            params![self.slot, jid, pic_id, uri, now_ms()],
        );
        self.put_picture(&jid, &uri);
        if uri != old_uri {
            // Open chats show members' pictures: they read them again.
            self.inbox.emit("profile", "", "", NET, None);
        }
    }

    /// One picture query, in turn with the others (`None`: not asked, or asked to wait).
    async fn lookup_picture(
        &self,
        client: &Arc<Client>,
        j: &Jid,
        group: bool,
        kind: ProfilePictureType,
        old_id: Option<&str>,
        common: Option<&Jid>,
    ) -> Option<Result<whatsapp_rust::ProfilePictureLookup, String>> {
        let target = if group { ProfilePictureTarget::Group(j) } else { ProfilePictureTarget::Contact(j) };
        let req = ProfilePictureRequest::new(target, kind).existing_id(old_id).common_gid(common);
        if !turn().await {
            return None;
        }
        Some(client.pictures().lookup(req).await.map_err(|e| e.to_string()))
    }

    /// A group both we and this person are in (theirs under either ID), for a picture they
    /// show only to people they share a group with.
    fn common_group(&self, jid: &str) -> Option<String> {
        let users: Vec<String> = self.with_alias(jid).iter().map(|j| Inbox::user_id(NET, j)).collect();
        let login = self.login(); // before the database is locked
        let db = self.inbox.db();
        users.iter().find_map(|u| {
            db.query_row(
                "SELECT r.portal_id FROM member m JOIN room r ON r.room_id=m.room_id
                 WHERE m.user_id=? AND m.membership='join' AND r.network=? AND r.login_id=? AND r.portal_id LIKE '%@g.us'
                 ORDER BY r.last_ts DESC LIMIT 1",
                params![u, NET, login],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .ok()
            .flatten()
        })
    }

    /// A group opened by the user: the pictures of the people who wrote in it lately (the
    /// most recent first), as WhatsApp loads them when they come on screen. Each is asked at
    /// most once a day, one query a second, alongside the others.
    pub(crate) fn group_pictures(&self, room: &str) {
        let Ok(client) = self.client() else { return };
        if !opened().lock().unwrap_or_else(|e| e.into_inner()).insert((self.slot, room.to_string())) {
            return; // already done this run
        }
        let users: Vec<String> = {
            let db = self.inbox.db();
            let Ok(mut st) = db.prepare(
                "SELECT sender FROM event WHERE room_id=? AND state_key IS NULL AND sender<>?
                 GROUP BY sender ORDER BY MAX(ts) DESC LIMIT 40",
            ) else {
                return;
            };
            st.query_map(params![room, crate::inbox::ME], |r| r.get(0)).map(|r| r.flatten().collect()).unwrap_or_default()
        };
        let wa = self.clone();
        tokio::spawn(async move {
            for u in users {
                let Some(jid) = jid_of_user(&u) else { continue };
                if wa.client().is_err() || cooling() {
                    return;
                }
                let _ = tokio::time::timeout(Duration::from_secs(60), wa.picture(&client, &jid, false)).await;
            }
        });
    }

    fn put_picture(&self, jid: &str, uri: &str) {
        let login = self.login(); // before the database is locked
        for j in self.with_alias(jid) {
            if is_person(&j) {
                let _ = self.inbox.db().execute(
                    "INSERT INTO profile (user_id, displayname, avatar) VALUES (?, '', ?) ON CONFLICT (user_id) DO UPDATE SET avatar=excluded.avatar WHERE avatar<>excluded.avatar",
                    params![Inbox::user_id(NET, &j), uri],
                );
            }
            let rooms: Vec<String> = {
                let db = self.inbox.db();
                // This account's chats only: another account may not be shown the same picture.
                let Ok(mut st) = db.prepare("SELECT room_id FROM room WHERE network=? AND login_id=? AND portal_id=?") else { continue };
                st.query_map(params![NET, login, j], |r| r.get(0)).map(|r| r.flatten().collect()).unwrap_or_default()
            };
            for room in rooms {
                self.inbox.set_room_field(&room, "avatar", uri);
            }
        }
    }

    // ---- Groups ----

    /// Names, members and the phone numbers behind them, for one group.
    pub(crate) async fn sync_group(&self, client: &Arc<Client>, room: &str, jid: &Jid) {
        if !turn().await {
            return;
        }
        let mut meta = match client.groups().fetch_metadata(jid).await {
            Ok(m) => m,
            Err(e) => {
                if !slowed_down(&e.to_string()) {
                    log::warn!("whatsapp: reading a group failed: {e}");
                }
                return;
            }
        };
        let _ = self.inbox.db().execute(
            "INSERT INTO wa_group_read (slot, jid, ts) VALUES (?,?,?) ON CONFLICT (slot, jid) DO UPDATE SET ts=excluded.ts",
            params![self.slot, jid.to_non_ad_string(), now_ms()],
        );
        client.groups().resolve_participant_addresses(&mut meta).await;
        if let Some(s) = meta.subject.as_deref().filter(|s| !s.is_empty()) {
            self.inbox.set_room_field(room, "name", s);
        }
        self.set_hierarchy(room, &meta.hierarchy());
        if let Some(d) = meta.description.as_deref() {
            self.inbox.set_room_field(room, "topic", d);
        }
        let mut members = vec![];
        let mut admins = vec![];
        for p in meta.participants.iter() {
            let id = p.jid.to_non_ad_string();
            if p.is_admin() || p.is_super_admin() {
                admins.push(id.clone());
                admins.extend(p.phone_number.iter().chain(p.lid.iter()).map(|j| j.to_non_ad_string()));
            }
            if let Some(pn) = &p.phone_number {
                self.link(&id, &pn.to_non_ad_string());
            }
            if let Some(lid) = &p.lid {
                self.link(&id, &lid.to_non_ad_string());
            }
            let uid = Inbox::user_id(NET, &id);
            self.inbox.set_member(room, &uid, "", "");
            self.member_contact_name(room, &id);
            if let Some(u) = p.username.as_deref().filter(|u| !u.is_empty()) {
                // A username names someone without a number to show.
                let _ = self.inbox.db().execute(
                    "INSERT INTO profile (user_id, displayname, avatar) VALUES (?,?,'') ON CONFLICT (user_id) DO UPDATE SET displayname=excluded.displayname WHERE displayname=''",
                    params![uid, format!("@{u}")],
                );
            }
            self.phone_fallback(&id);
            members.push(uid);
        }
        // Who may delete others' messages.
        self.inbox.set_setting(&format!("wa.admins.{room}"), &serde_json::to_string(&admins).unwrap_or_default());
        // Those no longer in the group.
        if !members.is_empty() {
            let list = serde_json::to_string(&members).unwrap_or_default();
            let _ = self.inbox.db().execute(
                "UPDATE member SET membership='leave' WHERE room_id=?1 AND user_id LIKE '@whatsapp\\_%' ESCAPE '\\' AND user_id NOT IN (SELECT value FROM json_each(?2))",
                params![room, list],
            );
        }
        self.inbox.emit("room", room, "", NET, None);
    }

    /// A DM chat without a name: the person's best known name, else their phone number.
    pub(crate) async fn name_dm(&self, client: &Arc<Client>, room: &str, jid: &str) {
        let jid = bare(jid);
        if !is_person(&jid) {
            return;
        }
        if jid == "0@s.whatsapp.net" {
            self.inbox.set_room_field(room, "name", "WhatsApp");
            return;
        }
        if self.alias(&jid).is_none()
            && let Ok(j) = jid.parse::<Jid>()
                && let Ok(Some(e)) = client.get_lid_pn_entry(&j).await {
                    self.link(&format!("{}@lid", e.lid), &format!("{}@s.whatsapp.net", e.phone_number));
                }
        self.phone_fallback(&jid);
        // This account's address book first: with several accounts the shared profile doesn't
        // carry it.
        let name: String = self
            .contact_of(&jid)
            .or_else(|| {
                self.with_alias(&jid).into_iter().find_map(|j| {
                    self.inbox
                        .db()
                        .query_row("SELECT displayname FROM profile WHERE user_id=?", [Inbox::user_id(NET, &j)], |r| r.get::<_, String>(0))
                        .ok()
                        .filter(|n| !n.is_empty())
                })
            })
            .unwrap_or_default();
        if !name.is_empty() {
            self.inbox.set_room_field(room, "name", &name);
        }
    }

    /// Rooms made before the account's number was known (login ''), merged into the room of
    /// the same chat or given the account. Messages present in both are kept once.
    pub(crate) fn adopt_rooms(&self) {
        // Only the first account was ever without a number (older versions had one account).
        if self.slot != 0 {
            return;
        }
        let Some(me) = self.me() else { return };
        let orphans: Vec<(String, String)> = {
            let db = self.inbox.db();
            let Ok(mut st) = db.prepare("SELECT room_id, portal_id FROM room WHERE network=? AND login_id=''") else { return };
            st.query_map([NET], |r| Ok((r.get(0)?, r.get(1)?))).map(|r| r.flatten().collect()).unwrap_or_default()
        };
        if orphans.is_empty() {
            return;
        }
        let mut merged = 0;
        for (src, portal) in orphans {
            let db = self.inbox.db();
            let dst: Option<String> = db
                .query_row("SELECT room_id FROM room WHERE network=? AND login_id=? AND portal_id=?", params![NET, me, portal], |r| r.get(0))
                .optional()
                .ok()
                .flatten();
            let Some(dst) = dst else {
                let _ = db.execute("UPDATE room SET login_id=? WHERE room_id=?", params![me, src]);
                continue;
            };
            drop(db);
            if self.inbox.merge_rooms(&src, &dst) {
                merged += 1;
            }
        }
        // Masked numbers given as names.
        let _ = self.inbox.db().execute("UPDATE room SET name='' WHERE network=? AND name LIKE '%∙%'", [NET]);
        log::info!("whatsapp: {merged} duplicate chats merged");
        self.inbox.emit("room", "", "", NET, None);
    }

    /// The phone's address book, starred messages, favourite chats and status audience: asked
    /// again once, since WhatsApp only sends them in full the first time a device syncs. An
    /// account linked before they were followed here would never get them otherwise (and could
    /// not post a status: its audience, kept by whatsapp-rust as the action goes by, stayed
    /// unknown). A replay says nothing of what the phone no longer has: contacts it doesn't
    /// name were deleted there.
    async fn resync_contacts(&self, client: &Arc<Client>) {
        if self.inbox.setting(&self.skey("phone_replayed")).as_deref() == Some("1") {
            return;
        }
        self.lock().replayed = Some(Default::default());
        self.replay_phone(client).await;
        self.lock().replayed = None;
    }

    async fn replay_phone(&self, client: &Arc<Client>) {
        use whatsapp_rust::{AppStateResyncMode, WAPatchName};
        match tokio::time::timeout(
            Duration::from_secs(120),
            client.resync_app_state([WAPatchName::CriticalUnblockLow, WAPatchName::RegularHigh], AppStateResyncMode::Snapshot),
        )
        .await
        {
            Ok(Ok(r)) if r.all_synced() => {
                self.inbox.set_setting(&self.skey("contacts_synced"), "1");
                self.inbox.set_setting(&self.skey("phone_replayed"), "1");
                self.forget_unseen_contacts();
                if client.status().audience().is_none() {
                    log::warn!("whatsapp: the phone gave no status audience");
                }
                let n: i64 = self.inbox.db().query_row("SELECT COUNT(*) FROM wa_contact WHERE slot=?", [self.slot], |r| r.get(0)).unwrap_or(0);
                log::info!("whatsapp: address book synced ({n} contacts)");
            }
            Ok(Ok(_)) => log::warn!("whatsapp: address book partly synced"),
            Ok(Err(e)) => log::warn!("whatsapp: address book sync failed: {e}"),
            Err(_) => log::warn!("whatsapp: address book sync timed out"),
        }
    }

    /// After a whole replay of the address book: the contacts it didn't name (deleted on the
    /// phone while this wasn't followed here).
    fn forget_unseen_contacts(&self) {
        let seen = self.lock().replayed.clone().unwrap_or_default();
        if seen.is_empty() {
            return; // nothing came: rather a replay not handled yet than an empty address book
        }
        let kept: Vec<String> = {
            let db = self.inbox.db();
            let Ok(mut st) = db.prepare("SELECT jid FROM wa_contact WHERE slot=?") else { return };
            st.query_map([self.slot], |r| r.get(0)).map(|r| r.flatten().collect()).unwrap_or_default()
        };
        for jid in kept {
            if !self.with_alias(&jid).iter().any(|j| seen.contains(j)) {
                self.contact_removed(&jid);
            }
        }
    }

    /// At each connection: every group's name, members and picture, and every chat's picture.
    pub(crate) async fn sync_identities(&self, client: Arc<Client>) {
        self.adopt_rooms();
        self.merge_alias_duplicates();
        self.resync_contacts(&client).await;
        let login = self.me().unwrap_or_default();
        // DMs left without a name.
        let unnamed: Vec<(String, String)> = {
            let db = self.inbox.db();
            match db.prepare("SELECT room_id, portal_id FROM room WHERE network=? AND login_id=? AND is_dm=1 AND name=''") {
                Ok(mut st) => st.query_map(params![NET, login], |r| Ok((r.get(0)?, r.get(1)?))).map(|r| r.flatten().collect()).unwrap_or_default(),
                Err(_) => vec![],
            }
        };
        for (room, jid) in unnamed {
            self.name_dm(&client, &room, &jid).await;
        }
        match tokio::time::timeout(Duration::from_secs(60), client.groups().list_participating()).await {
            Ok(Ok(groups)) => {
                log::info!("whatsapp: {} groups", groups.len());
                let mut done = 0;
                for g in groups {
                    if self.client().is_err() || cooling() {
                        break;
                    }
                    let chat = g.id.to_non_ad_string();
                    // The list itself names the group; its members are read again once a day.
                    let Some(room) = self.room(&chat, true, g.subject.as_deref().unwrap_or_default()) else { continue };
                    self.set_hierarchy(&room, &g.hierarchy);
                    let read: i64 =
                        self.inbox.db().query_row("SELECT ts FROM wa_group_read WHERE slot=? AND jid=?", params![self.slot, chat], |r| r.get(0)).unwrap_or(0);
                    if now_ms() - read < GROUP_TTL_MS {
                        continue;
                    }
                    if tokio::time::timeout(Duration::from_secs(60), self.sync_group(&client, &room, &g.id)).await.is_ok() {
                        done += 1;
                    }
                }
                log::info!("whatsapp: {done} groups read");
            }
            Ok(Err(e)) => log::warn!("whatsapp: listing groups failed: {e}"),
            Err(_) => log::warn!("whatsapp: listing groups timed out"),
        }
        let chats: Vec<String> = {
            let db = self.inbox.db();
            let Ok(mut st) = db.prepare(
                "SELECT portal_id FROM room WHERE network=? AND login_id=? AND kind IN ('chat','community')
                 AND (portal_id LIKE '%@g.us' OR portal_id LIKE '%@s.whatsapp.net' OR portal_id LIKE '%@lid') ORDER BY last_ts DESC",
            ) else {
                return;
            };
            st.query_map(params![NET, login], |r| r.get(0)).map(|r| r.flatten().collect()).unwrap_or_default()
        };
        log::info!("whatsapp: {} chat pictures to check", chats.len());
        for chat in chats {
            if self.client().is_err() || cooling() {
                return; // disconnected, or asked to slow down: the rest at the next connection
            }
            // Spaced by `turn` inside, one query a second at most.
            let _ = tokio::time::timeout(Duration::from_secs(60), self.picture(&client, &chat, false)).await;
        }
        log::info!("whatsapp: names, members and pictures up to date");
        self.inbox.emit("profile", "", "", NET, None);
    }

    /// Where a group sits in a community, as WhatsApp shows it: the community itself is not a
    /// chat (its room is kept as kind 'community', for its name and picture), and its groups,
    /// announcements included, are listed under it (`wa.community.<room>` = "<community JID>|<kind>").
    pub(crate) fn set_hierarchy(&self, room: &str, h: &GroupHierarchy) {
        let key = format!("wa.community.{room}");
        let (kind, link) = match h {
            GroupHierarchy::Community => ("community", String::new()),
            GroupHierarchy::Subgroup { parent, kind } => {
                let role = match kind {
                    SubgroupKind::Announcement => "announcement",
                    SubgroupKind::General => "general",
                    _ => "",
                };
                ("chat", format!("{}|{role}", parent.to_non_ad_string()))
            }
            _ => ("chat", String::new()),
        };
        let mut changed = self
            .inbox
            .db()
            .execute("UPDATE room SET kind=?2 WHERE room_id=?1 AND kind IN ('chat','community') AND kind<>?2", params![room, kind])
            .unwrap_or(0)
            > 0;
        if self.inbox.setting(&key).unwrap_or_default() != link {
            if link.is_empty() {
                let _ = self.inbox.db().execute("DELETE FROM setting WHERE key=?", [&key]);
            } else {
                self.inbox.set_setting(&key, &link);
                // The community's own room: its name and picture head its groups in the list.
                let parent = link.split('|').next().unwrap_or_default().to_string();
                if let Some(p) = self.room(&parent, true, "") {
                    let _ = self.inbox.db().execute("UPDATE room SET kind='community' WHERE room_id=? AND kind='chat'", [&p]);
                }
            }
            changed = true;
        }
        if changed {
            self.inbox.emit("room", room, "", NET, None);
        }
    }

    /// A group notification: name, description, picture or members changed.
    pub(crate) fn on_group_update(&self, client: &Arc<Client>, group: &Jid, action: &GroupNotificationAction) {
        let chat = group.to_non_ad_string();
        let Some(room) = self.room(&chat, true, "") else { return };
        match action {
            GroupNotificationAction::Subject { subject, .. } => self.inbox.set_room_field(&room, "name", subject),
            _ => {
                // Members, roles or settings: read the group again.
                let (wa, client, jid) = (self.clone(), client.clone(), group.clone());
                tokio::spawn(async move { wa.sync_group(&client, &room, &jid).await });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inbox::ChangeListener;

    struct Quiet;
    impl ChangeListener for Quiet {
        fn on_change(&self, _: String) {}
    }

    /// Only a message's author changes it; in a group an admin may delete it too.
    #[test]
    fn only_the_author_or_an_admin_changes_a_message() {
        let dir = std::env::temp_dir().join(format!("omni-wa-author-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let inbox = Arc::new(Inbox::open(&dir, Arc::new(Quiet)).unwrap());
        let wa = Wa::new(inbox.clone(), dir.clone(), 0);
        let (room, _) = inbox.room_for(NET, "", "g@g.us", false, "G");
        let add = |id: &str, sender: &str, mine: bool| {
            inbox.add_message(NET, crate::inbox::NewMessage { room: &room, remote_id: id, remote_sender: sender, mine, ts: 1, content: serde_json::json!({ "msgtype": "m.text", "body": "hi" }), status: "sent", live: false });
        };
        add("alice1", "41790000000@s.whatsapp.net", false);
        add("mine1", "", true);
        wa.link("111@lid", "41790000000@s.whatsapp.net");
        // The author, under either of her IDs (and from any of her devices).
        assert!(wa.may_change(&room, "alice1", "41790000000:3@s.whatsapp.net", false, true, false));
        assert!(wa.may_change(&room, "alice1", "111@lid", false, true, true));
        // Someone else: neither an edit nor a deletion, unless an admin deletes.
        assert!(!wa.may_change(&room, "alice1", "222@lid", false, true, false));
        assert!(!wa.may_change(&room, "alice1", "222@lid", false, true, true));
        assert!(!wa.may_change(&room, "mine1", "222@lid", false, false, true));
        inbox.set_setting(&format!("wa.admins.{room}"), r#"["222@lid"]"#);
        assert!(wa.may_change(&room, "alice1", "222@lid", false, true, true));
        assert!(!wa.may_change(&room, "alice1", "222@lid", false, true, false));
        assert!(!wa.may_change(&room, "alice1", "222@lid", false, false, true));
        // The user's own devices: their own messages.
        assert!(wa.may_change(&room, "mine1", "", true, true, false));
        assert!(!wa.may_change(&room, "alice1", "", true, true, false));
        // Not stored: nothing to change.
        assert!(!wa.may_change(&room, "nope", "111@lid", false, true, true));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Names across both IDs of a person, without the engine locking itself up.
    #[test]
    fn names_follow_aliases_without_deadlock() {
        let dir = std::env::temp_dir().join(format!("omni-wa-id-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let inbox = Arc::new(Inbox::open(&dir, Arc::new(Quiet)).unwrap());
        let wa = Wa::new(inbox.clone(), dir.clone(), 0);
        let (tx, rx) = std::sync::mpsc::channel();
        let w = wa.clone();
        std::thread::spawn(move || {
            w.link("111@lid", "41790000000@s.whatsapp.net");
            w.push_name("111@lid", "Pseudo");
            let push = w.best_name("111@lid", "Pseudo");
            w.contact_name("41790000000@s.whatsapp.net", "Alice Martin");
            let contact = w.best_name("111@lid", "Pseudo");
            w.push_name("111@lid", "Autre pseudo"); // the address book keeps winning
            let masked = w.best_name("222@lid", "+41∙∙∙∙∙∙∙53");
            let _ = tx.send((push, contact, masked));
        });
        let (push, contact, masked) = rx.recv_timeout(std::time::Duration::from_secs(5)).expect("the engine locked itself up");
        assert_eq!(push, "Pseudo");
        assert_eq!(contact, "Alice Martin");
        assert_eq!(masked, "");
        let name = |u: &str| -> String { inbox.db().query_row("SELECT displayname FROM profile WHERE user_id=?", [Inbox::user_id(NET, u)], |r| r.get(0)).unwrap() };
        assert_eq!(name("111@lid"), "Alice Martin");
        assert_eq!(name("41790000000@s.whatsapp.net"), "Alice Martin");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// One person's chats under the phone number and the LID become one, and stay one.
    #[test]
    fn lid_and_phone_chats_are_one() {
        let dir = std::env::temp_dir().join(format!("omni-wa-lid-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let inbox = Arc::new(Inbox::open(&dir, Arc::new(Quiet)).unwrap());
        let wa = Wa::new(inbox.clone(), dir.clone(), 0);
        let (pn, lid) = ("41790000002@s.whatsapp.net", "333@lid");
        let by_pn = wa.room(pn, false, "Samuel").unwrap();
        let by_lid = wa.room(lid, false, "Samuel").unwrap();
        assert_ne!(by_pn, by_lid);
        wa.link(lid, pn);
        let rooms = |p: &str| -> i64 { inbox.db().query_row("SELECT COUNT(*) FROM room WHERE portal_id=?", [p], |r| r.get(0)).unwrap() };
        assert_eq!((rooms(pn), rooms(lid)), (1, 0), "the LID's chat went into the phone number's");
        assert_eq!(wa.room(lid, false, "Samuel").as_deref(), Some(by_pn.as_str()), "no new chat under the LID");
        assert_eq!(wa.chat_room(lid).as_deref(), Some(by_pn.as_str()));
        // Duplicates left by an older version: merged at the next connection.
        let (pn2, lid2) = ("41790000003@s.whatsapp.net", "444@lid");
        let a = wa.room(pn2, false, "").unwrap();
        let _ = wa.room(lid2, false, "").unwrap();
        inbox.db().execute("INSERT INTO wa_alias (slot, jid, other) VALUES (0,?1,?2), (0,?2,?1)", params![lid2, pn2]).unwrap();
        wa.merge_alias_duplicates();
        assert_eq!((rooms(pn2), rooms(lid2)), (1, 0));
        assert_eq!(wa.room(lid2, false, "").as_deref(), Some(a.as_str()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A phone number given to someone else: the old LID is no longer tied to it, so the two
    /// people's chats are never merged.
    #[test]
    fn recycled_number_unlinks_the_old_lid() {
        let dir = std::env::temp_dir().join(format!("omni-wa-recycled-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let inbox = Arc::new(Inbox::open(&dir, Arc::new(Quiet)).unwrap());
        let wa = Wa::new(inbox.clone(), dir.clone(), 0);
        let (pn, old, new) = ("41790000009@s.whatsapp.net", "901@lid", "902@lid");
        let old_room = wa.room(old, false, "Ancien").unwrap();
        wa.link(old, pn);
        wa.link(new, pn);
        assert_eq!(wa.alias(pn).as_deref(), Some(new));
        assert_eq!(wa.alias(new).as_deref(), Some(pn));
        assert_eq!(wa.alias(old), None, "the old LID keeps no link to the number");
        let pn_room = wa.room(pn, false, "Nouveau").unwrap();
        wa.merge_alias_duplicates();
        let alive: i64 = inbox.db().query_row("SELECT COUNT(*) FROM room WHERE room_id IN (?,?)", params![old_room, pn_room], |r| r.get(0)).unwrap();
        assert_eq!(alive, 2, "the old person's chat stays apart");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn fresh(tag: &str) -> (std::path::PathBuf, Arc<Inbox>) {
        let dir = std::env::temp_dir().join(format!("omni-wa-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let inbox = Arc::new(Inbox::open(&dir, Arc::new(Quiet)).unwrap());
        (dir, inbox)
    }

    #[test]
    fn full_picture_stays_with_its_chat_and_account() {
        let (dir, inbox) = fresh("full-picture");
        let wa = Wa::new(inbox.clone(), dir.clone(), 0);
        let (chat, person) = ("123@g.us", "456@lid");
        let group = wa.room(chat, true, "").unwrap();
        let dm = wa.room(person, false, "").unwrap();
        let member = Inbox::user_id(NET, person);
        assert_eq!(wa.photo_target(&dm, person, "").as_deref(), Some(person));
        assert_eq!(wa.photo_target(&group, chat, "").as_deref(), Some(chat));
        assert_eq!(wa.photo_target(&group, chat, &member), None);
        inbox.set_member(&group, &member, "Member", "");
        assert_eq!(wa.photo_target(&group, chat, &member).as_deref(), Some(person));
        assert_eq!(wa.photo_target(&group, chat, person), None);
        assert_eq!(wa.photo_target(&group, "status@broadcast", ""), None);
        let uri = full_picture_uri("one", person, "id1");
        assert_ne!(uri, full_picture_uri("two", person, "id1"));
        assert_ne!(uri, full_picture_uri("one", chat, "id1"));
        assert_ne!(uri, full_picture_uri("one", person, "id2"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The tables of an older version (one set for every account): their rows become the first
    /// account's, the LID pairs are kept by the other accounts too, and they read their address
    /// book again. Done once.
    #[test]
    fn older_tables_become_the_first_accounts() {
        let (dir, inbox) = fresh("migrate");
        inbox
            .db()
            .execute_batch(
                "CREATE TABLE wa_contact (jid TEXT PRIMARY KEY, name TEXT NOT NULL);
                 CREATE TABLE wa_alias (jid TEXT PRIMARY KEY, other TEXT NOT NULL);
                 CREATE TABLE wa_picture (jid TEXT PRIMARY KEY, pic_id TEXT NOT NULL, uri TEXT NOT NULL, checked INTEGER NOT NULL);
                 CREATE TABLE wa_group_read (jid TEXT PRIMARY KEY, ts INTEGER NOT NULL);
                 INSERT INTO wa_contact VALUES ('41790000000@s.whatsapp.net', 'Maman');
                 INSERT INTO wa_alias VALUES ('111@lid', '41790000000@s.whatsapp.net'), ('41790000000@s.whatsapp.net', '111@lid');
                 INSERT INTO wa_picture VALUES ('41790000000@s.whatsapp.net', 'p1', 'mxc://omni.local/a', 5);
                 INSERT INTO wa_group_read VALUES ('1@g.us', 7);
                 CREATE TABLE wa_poll (remote_id TEXT PRIMARY KEY, room_id TEXT NOT NULL, chat TEXT NOT NULL, creator TEXT NOT NULL,
                     sender TEXT NOT NULL DEFAULT '', from_me INTEGER NOT NULL, secret BLOB NOT NULL, options TEXT NOT NULL);
                 INSERT INTO wa_poll VALUES ('P1', '!r:omni.local', '1@g.us', 'c', '', 1, x'00', '[]');",
            )
            .unwrap();
        inbox.set_setting("slots.whatsapp", "0,2");
        inbox.set_setting("wa.contacts_synced", "1");
        inbox.set_setting("wa#2.contacts_synced", "1");
        let first = Wa::new(inbox.clone(), dir.clone(), 0);
        let second = Wa::new(inbox.clone(), dir.clone(), 2);
        let count = |q: &str| -> i64 { inbox.db().query_row(q, [], |r| r.get(0)).unwrap() };
        assert_eq!(first.best_name("111@lid", ""), "Maman", "the first account keeps its address book");
        assert_eq!(second.best_name("111@lid", "Pseudo"), "Pseudo", "not the second's");
        assert_eq!(second.alias("111@lid").as_deref(), Some("41790000000@s.whatsapp.net"), "the pairs are kept by every account");
        assert_eq!(count("SELECT COUNT(*) FROM wa_picture WHERE slot=0 AND uri='mxc://omni.local/a'"), 1);
        assert_eq!(count("SELECT COUNT(*) FROM wa_group_read WHERE slot=0 AND ts=7"), 1);
        assert_eq!(count("SELECT COUNT(*) FROM wa_contact WHERE slot<>0"), 0);
        assert_eq!(inbox.setting("wa.contacts_synced").as_deref(), Some("1"));
        assert_eq!(inbox.setting("wa#2.contacts_synced"), None, "the second account reads its own address book again");
        assert_eq!(count("SELECT COUNT(*) FROM wa_poll WHERE remote_id='P1' AND room_id='!r:omni.local'"), 1, "polls kept");
        // The same poll seen by two accounts in one group: one copy each.
        inbox.db().execute("INSERT INTO wa_poll SELECT 'P1', '!other:omni.local', chat, creator, sender, 0, secret, options FROM wa_poll", []).unwrap();
        assert_eq!(count("SELECT COUNT(*) FROM wa_poll WHERE remote_id='P1'"), 2);
        // Again: nothing changes.
        let _ = Wa::new(inbox.clone(), dir.clone(), 0);
        assert_eq!(count("SELECT COUNT(*) FROM wa_alias"), 4);
        assert_eq!(count("SELECT COUNT(*) FROM sqlite_master WHERE name LIKE '%\\_old' ESCAPE '\\'"), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Two WhatsApp accounts: one's address book, LID pairs and pictures never reach the
    /// other's chats, and its merges never touch the other's.
    #[test]
    fn accounts_keep_who_is_who_apart() {
        let (dir, inbox) = fresh("apart");
        inbox.set_setting("wa.me", "41000000001@s.whatsapp.net");
        inbox.set_setting("wa#1.me", "41000000002@s.whatsapp.net");
        let (one, two) = (Wa::new(inbox.clone(), dir.clone(), 0), Wa::new(inbox.clone(), dir.clone(), 1));
        let (pn, lid) = ("41790000005@s.whatsapp.net", "555@lid");
        let two_pn = two.room(pn, false, "Jean").unwrap();
        let two_lid = two.room(lid, false, "Jean").unwrap();
        let one_pn = one.room(pn, false, "").unwrap();
        assert_ne!(one_pn, two_pn, "each account its own chat");
        one.link(lid, pn);
        one.contact_name(pn, "Papa");
        assert_eq!(two.alias(lid), None, "the first account's pair is its own");
        assert_eq!(two.best_name(pn, "Jean"), "Jean", "the first account's address book is its own");
        let name = |r: &str| -> String { inbox.db().query_row("SELECT name FROM room WHERE room_id=?", [r], |x| x.get(0)).unwrap() };
        assert_eq!(name(&one_pn), "Papa");
        assert_eq!(name(&two_pn), "Jean");
        assert!(inbox.portal(&two_lid).is_some(), "the second account's chats stay apart");
        one.put_picture(pn, "mxc://omni.local/p");
        let avatar = |r: &str| -> String { inbox.db().query_row("SELECT avatar FROM room WHERE room_id=?", [r], |x| x.get(0)).unwrap() };
        assert_eq!(avatar(&one_pn), "mxc://omni.local/p");
        assert_eq!(avatar(&two_pn), "", "a picture one account may see is not shown in the other's chat");
        // The second account's own pair merges its own chats only.
        two.link(lid, pn);
        assert!(inbox.portal(&two_lid).is_none());
        assert!(inbox.portal(&one_pn).is_some());
        // Logged out: what it knew goes, the other's stays.
        one.forget_identity();
        assert_eq!(one.alias(lid), None);
        assert_eq!(two.alias(lid).as_deref(), Some(pn));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A push name kept per group by an older version gives way to the address book's name.
    #[test]
    fn group_member_takes_the_address_book_name() {
        let dir = std::env::temp_dir().join(format!("omni-wa-member-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let inbox = Arc::new(Inbox::open(&dir, Arc::new(Quiet)).unwrap());
        inbox.set_setting("wa.me", "41790000010@s.whatsapp.net");
        let wa = Wa::new(inbox.clone(), dir.clone(), 0);
        let group = wa.room("120363000000000001@g.us", true, "Famille").unwrap();
        let uid = Inbox::user_id(NET, "41790000001@s.whatsapp.net");
        inbox.set_member(&group, &uid, "vieux pseudo", "");
        wa.contact_name("41790000001@s.whatsapp.net", "Bob Durand");
        let shown: String = inbox
            .db()
            .query_row(
                "SELECT COALESCE(NULLIF(m.displayname, ''), p.displayname) FROM member m JOIN profile p ON p.user_id=m.user_id WHERE m.user_id=?",
                [&uid],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(shown, "Bob Durand");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Two accounts: the first one's address-book name for a person never shows in a group of
    /// the second one; each account's groups show its own names.
    #[test]
    fn address_book_names_stay_with_their_account() {
        let dir = std::env::temp_dir().join(format!("omni-wa-scope-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let inbox = Arc::new(Inbox::open(&dir, Arc::new(Quiet)).unwrap());
        let (a, b) = (Wa::new(inbox.clone(), dir.clone(), 0), Wa::new(inbox.clone(), dir.clone(), 1));
        inbox.set_setting(&a.skey("me"), "41790000010@s.whatsapp.net");
        inbox.set_setting(&b.skey("me"), "41790000020@s.whatsapp.net");
        let ga = a.room("120363000000000001@g.us", true, "Famille").unwrap();
        let gb = b.room("120363000000000002@g.us", true, "Travail").unwrap();
        let bob = "41790000003@s.whatsapp.net";
        let uid = Inbox::user_id(NET, bob);
        a.sender_seen(&ga, bob, true);
        b.sender_seen(&gb, bob, true);
        a.contact_name(bob, "Mon chéri");
        b.push_name(bob, "Bob");
        let shown = |room: &str| -> String {
            inbox
                .db()
                .query_row(
                    "SELECT COALESCE(NULLIF(m.displayname, ''), p.displayname, '') FROM member m LEFT JOIN profile p ON p.user_id=m.user_id WHERE m.room_id=? AND m.user_id=?",
                    params![room, uid],
                    |r| r.get(0),
                )
                .unwrap()
        };
        assert_eq!(shown(&gb), "Bob");
        assert_eq!(shown(&ga), "Mon chéri");
        // B's own address book names Bob in B's group without touching A's.
        b.contact_name(bob, "Bob (boulot)");
        assert_eq!((shown(&ga), shown(&gb)), ("Mon chéri".to_string(), "Bob (boulot)".to_string()));
        // A group A joins later shows A's name too.
        let ga2 = a.room("120363000000000003@g.us", true, "Amis").unwrap();
        a.sender_seen(&ga2, bob, true);
        assert_eq!(shown(&ga2), "Mon chéri");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An only account's names are on the profiles; once a second one is linked they go back to
    /// the first one's chats. A contact deleted on the phone is one no more.
    #[test]
    fn names_leave_the_profiles_and_deleted_contacts_go() {
        let dir = std::env::temp_dir().join(format!("omni-wa-second-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let inbox = Arc::new(Inbox::open(&dir, Arc::new(Quiet)).unwrap());
        let a = Wa::new(inbox.clone(), dir.clone(), 0);
        inbox.set_setting(&a.skey("me"), "41790000010@s.whatsapp.net");
        let (bob, eve) = ("41790000003@s.whatsapp.net", "41790000004@s.whatsapp.net");
        let ga = a.room("120363000000000001@g.us", true, "Famille").unwrap();
        a.sender_seen(&ga, bob, true);
        a.contact_name(bob, "Mon chéri");
        let profile = || -> String { inbox.db().query_row("SELECT displayname FROM profile WHERE user_id=?", [Inbox::user_id(NET, bob)], |r| r.get(0)).unwrap() };
        let member = || -> String { inbox.db().query_row("SELECT displayname FROM member WHERE room_id=? AND user_id=?", params![ga, Inbox::user_id(NET, bob)], |r| r.get(0)).unwrap() };
        assert_eq!((profile(), member()), ("Mon chéri".to_string(), String::new()));
        let b = Wa::new(inbox.clone(), dir.clone(), 1);
        inbox.set_setting(&b.skey("me"), "41790000020@s.whatsapp.net");
        b.scope_names();
        assert_eq!((profile(), member()), ("+41790000003".to_string(), "Mon chéri".to_string()));
        // Restarted: the name stays.
        a.init_identity();
        assert_eq!(member(), "Mon chéri");
        // A replay that names only Eve: Bob was deleted on the phone.
        a.lock().replayed = Some(Default::default());
        a.contact_name(eve, "Eve");
        a.forget_unseen_contacts();
        assert_eq!((a.contact_of(bob), a.contact_of(eve)), (None, Some("Eve".to_string())));
        assert_eq!((profile(), member()), ("+41790000003".to_string(), String::new()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Runs the merge on a copy of a real engine folder (OMNI_TEST_DIR); skipped without one.
    #[test]
    fn merges_rooms_made_before_the_account_was_known() {
        let Ok(dir) = std::env::var("OMNI_TEST_DIR") else { return };
        let dir = std::path::PathBuf::from(dir);
        let inbox = Arc::new(Inbox::open(&dir, Arc::new(Quiet)).unwrap());
        let count = |q: &str| -> i64 { inbox.db().query_row(q, [], |r| r.get(0)).unwrap() };
        let events_before = count("SELECT COUNT(DISTINCT m.remote_id) FROM rs_message m JOIN room r ON r.room_id=m.room_id WHERE r.network='whatsapp'");
        let wa = Wa::new(inbox.clone(), dir.clone(), 0);
        wa.adopt_rooms();
        assert_eq!(count("SELECT COUNT(*) FROM room WHERE network='whatsapp' AND login_id=''"), 0);
        assert_eq!(count("SELECT COUNT(*) FROM (SELECT portal_id FROM room WHERE network='whatsapp' GROUP BY portal_id HAVING COUNT(*)>1)"), 0);
        let events_after = count("SELECT COUNT(DISTINCT m.remote_id) FROM rs_message m JOIN room r ON r.room_id=m.room_id WHERE r.network='whatsapp'");
        assert_eq!(events_before, events_after, "no message lost");
        assert_eq!(count("SELECT COUNT(*) FROM (SELECT room_id, remote_id FROM rs_message GROUP BY 1,2 HAVING COUNT(*)>1)"), 0, "no message twice");
        assert_eq!(count("SELECT COUNT(*) FROM event WHERE room_id NOT IN (SELECT room_id FROM room)"), 0);
        assert_eq!(count("SELECT COUNT(*) FROM room WHERE name LIKE '%∙%'"), 0);
        eprintln!("rooms now: {}", count("SELECT COUNT(*) FROM room WHERE network='whatsapp'"));
    }
}
