//! What people are called on screen, the same way for every network: their name, else their
//! username, else their phone number (written out), else "Someone" in the app's language.
//! Never an ID of the app (`@snapchat_…:omni.local`) nor a bare number. A person shown without
//! a name is asked for once from their network (where it has a lookup), and the chats they are
//! in are drawn again when the name arrives.

use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, OnceLock};

use rusqlite::{OptionalExtension, params};

use crate::engine::Engine;
use crate::inbox::{Inbox, ME};

/// A system line's content (someone added to a group, a call, a new name): `{kind, target?,
/// text?}`. Its author is the message's sender; `target` is the person concerned, whose name
/// is given as `target_name` when the message is read (see [Engine::notice_names]).
pub(crate) const NOTICE: &str = "com.omnichat.notice";

/// The network and the network's own ID of an app user ID (`@<network>_<remote>:omni.local`).
pub(crate) fn split_user(user: &str) -> Option<(&str, &str)> {
    let rest = user.strip_prefix('@')?;
    let local = rest.strip_suffix(":omni.local").unwrap_or(rest);
    let (net, remote) = local.split_once('_')?;
    (!net.is_empty() && !remote.is_empty()).then_some((net, remote))
}

/// A name that can be shown: not empty, not an app ID, not a bare number (a phone number with
/// its "+" is written out). `network` tells where a plain number is a real name (SMS senders
/// such as short codes).
pub(crate) fn usable(name: &str, network: &str) -> Option<String> {
    let n = name.trim();
    if n.is_empty() || is_app_id(n) {
        return None;
    }
    if let Some(digits) = n.strip_prefix('+')
        && digits.len() >= 6
        && digits.chars().all(|c| c.is_ascii_digit())
    {
        return Some(format_phone(n));
    }
    if n.chars().all(|c| c.is_ascii_digit() || c == ' ') && network != "sms" {
        return None;
    }
    Some(n.to_string())
}

/// An ID of the app (`@<network>_<remote>:omni.local`), never shown.
pub(crate) fn is_app_id(s: &str) -> bool {
    let s = s.trim();
    s.starts_with('@') && s.ends_with(":omni.local")
}

/// The phone number behind an app user ID, when the ID is one (WhatsApp, SMS).
fn phone_of_id(network: &str, remote: &str) -> Option<String> {
    let digits = match network {
        "whatsapp" => remote.strip_suffix("_s.whatsapp.net")?.split('_').next()?,
        "sms" | "signal" => remote.strip_prefix('+')?,
        _ => return None,
    };
    (digits.len() >= 6 && digits.chars().all(|c| c.is_ascii_digit())).then(|| format_phone(&format!("+{digits}")))
}

/// An international number written as people read it ("+41 79 000 00 01"): the country code,
/// then the number in the groups its country uses (groups of three elsewhere).
pub(crate) fn format_phone(e164: &str) -> String {
    let Some(digits) = e164.strip_prefix('+').filter(|d| d.chars().all(|c| c.is_ascii_digit()) && d.len() >= 6) else {
        return e164.to_string();
    };
    const TWO: &[&str] = &[
        "20", "27", "30", "31", "32", "33", "34", "36", "39", "40", "41", "43", "44", "45", "46", "47", "48", "49", "51", "52", "53", "54", "55",
        "56", "57", "58", "60", "61", "62", "63", "64", "65", "66", "81", "82", "84", "86", "90", "91", "92", "93", "94", "95", "98",
    ];
    let cc_len = if digits.starts_with('1') || digits.starts_with('7') {
        1
    } else if TWO.iter().any(|p| digits.starts_with(p)) {
        2
    } else {
        3
    };
    let (cc, national) = digits.split_at(cc_len);
    let groups: Vec<usize> = match (cc, national.len()) {
        ("1", 10) => vec![3, 3, 4],
        ("7", 10) => vec![3, 3, 2, 2],
        ("33" | "32", 9) => vec![1, 2, 2, 2, 2],
        ("41" | "34", 9) => vec![2, 3, 2, 2],
        ("39", 10) => vec![3, 3, 4],
        ("44", 10) => vec![4, 6],
        ("49", 10 | 11) => vec![3, national.len() - 3],
        ("351", 9) => vec![3, 3, 3],
        _ => vec![],
    };
    let mut parts: Vec<&str> = vec![];
    if groups.is_empty() {
        let mut rest = national;
        while rest.len() > 4 {
            let (a, b) = rest.split_at(3);
            parts.push(a);
            rest = b;
        }
        if !rest.is_empty() {
            parts.push(rest);
        }
    } else {
        let mut at = 0;
        for g in &groups {
            parts.push(&national[at..at + g]);
            at += g;
        }
    }
    let sep = if cc == "1" { "-" } else { " " };
    format!("+{cc} {}", parts.join(sep))
}

/// "Someone", in the language the app was set to (`set_locale`), as the app's I18n tables say it.
pub(crate) fn someone(locale: &str) -> &'static str {
    match locale.split([',', '-', '_']).next().unwrap_or_default() {
        "fr" => "Quelqu’un",
        "de" => "Jemand",
        "es" => "Alguien",
        "it" => "Qualcuno",
        "pt" => "Alguém",
        _ => "Someone",
    }
}

/// "You" (the user), in the language the app was set to, as the app's I18n tables say it.
pub(crate) fn you(locale: &str) -> &'static str {
    match locale.split([',', '-', '_']).next().unwrap_or_default() {
        "fr" => "Vous",
        "de" => "Du",
        "es" => "Tú",
        "it" => "Tu",
        "pt" => "Você",
        _ => "You",
    }
}

impl Inbox {
    /// What a person is called here, when anything names them: their name in this chat or on
    /// their profile, their username, their phone number. None: nothing known yet.
    pub fn known_name(&self, room: &str, user: &str) -> Option<String> {
        let (network, remote) = split_user(user).unwrap_or(("", ""));
        let (name, username, phone): (String, String, String) = self
            .db()
            .query_row(
                "SELECT COALESCE(NULLIF(m.displayname, ''), p.displayname, ''),
                        COALESCE(CASE WHEN json_valid(p.extra) THEN json_extract(p.extra, '$.username') END, ''),
                        COALESCE(CASE WHEN json_valid(p.extra) THEN json_extract(p.extra, '$.phone') END, '')
                 FROM (SELECT ?1 AS user_id) u LEFT JOIN member m ON m.room_id=?2 AND m.user_id=u.user_id LEFT JOIN profile p ON p.user_id=u.user_id",
                params![user, room],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap_or_default();
        if let Some(n) = usable(&name, network) {
            return Some(n);
        }
        // Another chat may name them (a group's member list with its own names).
        let elsewhere: Option<String> = self
            .db()
            .query_row("SELECT displayname FROM member WHERE user_id=? AND displayname<>'' LIMIT 1", [user], |r| r.get(0))
            .optional()
            .ok()
            .flatten();
        if let Some(n) = elsewhere.and_then(|n| usable(&n, network)) {
            return Some(n);
        }
        let username = username.trim().trim_start_matches('@');
        if !username.is_empty() && !username.chars().all(|c| c.is_ascii_digit()) {
            return Some(username.to_string());
        }
        if let Some(p) = usable(&phone, "").filter(|p| p.starts_with('+')) {
            return Some(p);
        }
        if let Some(p) = phone_of_id(network, remote) {
            return Some(p);
        }
        // A WhatsApp LID: the phone number behind it when known, never its digits.
        if network == "whatsapp"
            && let Some(lid) = remote.strip_suffix("_lid")
        {
            let pn: Option<String> = self.db().query_row("SELECT other FROM wa_alias WHERE jid=? ORDER BY slot LIMIT 1", [format!("{lid}@lid")], |r| r.get(0)).optional().ok().flatten();
            if let Some(p) = pn.and_then(|pn| phone_of_id("whatsapp", &format!("{}_s.whatsapp.net", pn.split('@').next().unwrap_or_default()))) {
                return Some(p);
            }
        }
        None
    }

    /// What someone with no known name is called: "Someone", in the app's language.
    pub fn unknown_name(&self) -> &'static str {
        someone(&self.setting("locale").unwrap_or_default())
    }

    /// What the user is called in a sender's place: "You", in the app's language.
    pub fn you_label(&self) -> &'static str {
        you(&self.setting("locale").unwrap_or_default())
    }

    /// People's names just learned: every chat they are in, or wrote in, is drawn again (its
    /// messages, its members, its line in the list) and one-to-one chats without a name take theirs.
    pub fn names_learned(&self, network: &str, users: &[String]) {
        let mut rooms: HashSet<String> = HashSet::new();
        for user in users {
            if let Some(name) = self.known_name("", user) {
                self.name_unnamed_dms(network, user, &name);
            }
            let db = self.db();
            for sql in ["SELECT DISTINCT room_id FROM member WHERE user_id=?", "SELECT DISTINCT room_id FROM event WHERE sender=?", "SELECT DISTINCT room_id FROM reaction WHERE sender=?"] {
                if let Ok(mut st) = db.prepare(sql) {
                    rooms.extend(st.query_map([user], |r| r.get::<_, String>(0)).map(|rows| rows.flatten().collect::<Vec<_>>()).unwrap_or_default());
                }
            }
        }
        for room in rooms {
            self.emit("profile", &room, "", network, None);
            self.emit("room", &room, "", network, None);
        }
    }
}

/// The one-time pass over what older versions stored (see [Inbox::repair_names_and_notices]).
const REPAIRED: &str = "repaired.names_notices.v1";

/// Discord's system lines as older versions wrote them, and what they are now (see `dc.rs`).
const DISCORD_OLD: [(&str, &str, &str); 5] = [
    ("added someone to the group", "Added a member", "member_added"),
    ("removed someone from the group", "Removed a member", "member_removed"),
    ("Call", "Started a call", "call_started"),
    ("changed the group name", "Changed the group name", "group_renamed"),
    ("changed the group icon", "Changed the group icon", "group_icon"),
];

impl Inbox {
    /// Once, on the first start of this version: what older versions stored is brought in line.
    /// Names that are an app ID are dropped (people's, chats'; a one-to-one chat takes its
    /// person's name when known), Snapchat's statuses its own app doesn't show are hidden (and
    /// their chats go back to where their last shown message puts them), and Discord's system
    /// lines get the form that names who did it.
    pub fn repair_names_and_notices(&self) {
        if self.setting(REPAIRED).is_some() {
            return;
        }
        let like_id = "@%:omni.local";
        let rooms: Vec<(String, String, bool)> = {
            let db = self.db();
            let _ = db.execute("UPDATE member SET displayname='' WHERE displayname LIKE ?", [like_id]);
            let _ = db.execute("UPDATE profile SET displayname='' WHERE displayname LIKE ?", [like_id]);
            db.prepare("SELECT room_id, network, is_dm FROM room WHERE name LIKE ?")
                .and_then(|mut st| st.query_map([like_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect())
                .unwrap_or_default()
        };
        for (room, _network, is_dm) in rooms {
            let other: Option<String> = if is_dm {
                self.db().query_row("SELECT user_id FROM member WHERE room_id=? AND user_id<>? LIMIT 1", params![room, ME], |r| r.get(0)).optional().ok().flatten()
            } else {
                None
            };
            let name = other.and_then(|u| self.known_name(&room, &u)).unwrap_or_default();
            let _ = self.db().execute("UPDATE room SET name=? WHERE room_id=?", params![name, room]);
        }
        // Notices of both networks, read once.
        let notices: Vec<(String, String, String)> = {
            let db = self.db();
            db.prepare(
                "SELECT e.event_id, r.network, e.content FROM event e JOIN room r ON r.room_id=e.room_id
                 WHERE r.network IN ('snapchat', 'discord') AND e.state_key IS NULL AND e.content LIKE '%m.notice%'
                   AND e.event_id NOT IN (SELECT event_id FROM hidden)",
            )
            .and_then(|mut st| st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect())
            .unwrap_or_default()
        };
        let mut hide = vec![];
        for (event, network, content) in notices {
            let Ok(mut c) = serde_json::from_str::<serde_json::Value>(&content) else { continue };
            if c["msgtype"] != "m.notice" || c.get(NOTICE).is_some() {
                continue;
            }
            let body = c["body"].as_str().unwrap_or_default().to_string();
            if network == "snapchat" && crate::snap::NOW_HIDDEN.contains(&body.as_str()) {
                c[crate::inbox::HIDDEN] = serde_json::json!("snapchat.repaired");
                hide.push(event.clone());
            } else if network == "discord" && body == "pinned a message" {
                c["body"] = serde_json::json!("Pinned a message");
            } else if network == "discord"
                && let Some((_, new, kind)) = DISCORD_OLD.iter().find(|(old, _, _)| *old == body)
            {
                c["body"] = serde_json::json!(new);
                c[NOTICE] = serde_json::json!({ "kind": kind });
            } else {
                continue;
            }
            let _ = self.db().execute("UPDATE event SET content=? WHERE event_id=?", params![c.to_string(), event]);
        }
        self.hide_events(&hide);
        if !hide.is_empty() {
            log::info!("{} stored notices hidden (statuses the network's app doesn't show)", hide.len());
        }
        self.set_setting(REPAIRED, "1");
    }
}

/// People shown without a name, waiting for their network's lookup (by network), and the ones
/// already asked for since the engine started (asked once).
fn wanted() -> &'static Mutex<(HashMap<String, Vec<(String, String)>>, HashSet<String>)> {
    static W: OnceLock<Mutex<(HashMap<String, Vec<(String, String)>>, HashSet<String>)>> = OnceLock::new();
    W.get_or_init(Default::default)
}

/// Whether this person's name was asked for (shown without one): its answer draws their chats again.
pub(crate) fn was_asked(user: &str) -> bool {
    wanted().lock().unwrap_or_else(|e| e.into_inner()).1.contains(user)
}

/// The networks whose people can be looked up by their ID.
fn can_look_up(network: &str) -> bool {
    matches!(network, "snapchat" | "discord" | "messenger" | "slack")
}

impl Engine {
    /// A sender's name as the app shows it: "You" for the user, else the person's name, username
    /// or phone number, else "Someone" (and the name is asked for, see [Engine::want_name]).
    pub(crate) fn display_name(&self, room: &str, user: &str) -> String {
        if user == ME {
            return self.inbox.you_label().into();
        }
        if let Some(n) = self.inbox.known_name(room, user) {
            return n;
        }
        self.want_name(room, user);
        self.inbox.unknown_name().to_string()
    }

    /// A system line's person concerned, named as the sender is (`target_name`). The user gets
    /// no name there: the app writes those lines with "you" (`target` is [ME]).
    pub(crate) fn notice_names(&self, room: &str, content: &mut serde_json::Value) {
        let Some(target) = content.get(NOTICE).and_then(|n| n.get("target")).and_then(|t| t.as_str()).map(str::to_string) else { return };
        if target == ME {
            if let Some(n) = content[NOTICE].as_object_mut() {
                n.remove("target_name");
            }
            return;
        }
        let name = self.display_name(room, &target);
        content[NOTICE]["target_name"] = serde_json::json!(name);
    }

    /// A chat's name when the stored one is no name (empty, an app ID, a bare number): in a
    /// one-to-one chat, the person's name (asked for when unknown), else "" (the app names it).
    /// None: the stored name is fine (or nothing better is known yet).
    pub(crate) fn shown_room_name(&self, room: &str, name: &str, network: &str, is_dm: bool) -> Option<String> {
        if !name.is_empty() && usable(name, network).is_some() {
            return None;
        }
        if name.is_empty() && !is_dm {
            return None;
        }
        if !is_dm {
            // A group may well be called "2024": only an app ID is no name there.
            return is_app_id(name).then(String::new);
        }
        let other: Option<String> = self
            .inbox
            .db()
            .query_row("SELECT user_id FROM member WHERE room_id=? AND user_id<>? LIMIT 1", params![room, ME], |r| r.get(0))
            .optional()
            .ok()
            .flatten();
        match other {
            // An unnamed one-to-one chat takes its person's name once known ("Unnamed chat" until then).
            Some(u) if name.is_empty() => self.inbox.known_name(room, &u).or_else(|| {
                self.want_name(room, &u);
                None
            }),
            Some(u) => Some(self.display_name(room, &u)),
            None if name.is_empty() => None,
            None => Some(self.inbox.unknown_name().to_string()),
        }
    }

    /// A person shown without a name: asked for from their network, once per run, together with
    /// the others shown at the same moment (one request for a whole group).
    pub(crate) fn want_name(&self, room: &str, user: &str) {
        let Some((network, _)) = split_user(user) else { return };
        if !can_look_up(network) {
            return;
        }
        let first = {
            let mut w = wanted().lock().unwrap_or_else(|e| e.into_inner());
            if !w.1.insert(user.to_string()) {
                return;
            }
            let q = w.0.entry(network.to_string()).or_default();
            q.push((room.to_string(), user.to_string()));
            q.len() == 1
        };
        if !first {
            return;
        }
        let network = network.to_string();
        let snap = self.snap_of(room);
        let msgr = self.msgr_of(room);
        let dc = (network == "discord").then(|| self.dc_of(room));
        let sk = (network == crate::slack::NET).then(|| self.sk_of(room));
        self.rt.spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(400)).await;
            let batch = wanted().lock().unwrap_or_else(|e| e.into_inner()).0.remove(&network).unwrap_or_default();
            let ids: Vec<String> = batch.iter().filter_map(|(_, u)| split_user(u).map(|(_, r)| r.to_string())).collect();
            if ids.is_empty() {
                return;
            }
            match network.as_str() {
                "snapchat" => {
                    if let Err(e) = snap.fetch_names(&ids).await {
                        log::info!("snapchat: names not read: {e}");
                    }
                }
                "messenger" => msgr.ask_contacts(&ids),
                crate::slack::NET => {
                    if let Some(sk) = sk {
                        sk.fetch_names(&ids).await;
                    }
                }
                "discord" => {
                    if let Some(dc) = dc {
                        dc.fetch_users(&ids).await;
                    }
                }
                _ => {}
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    struct Sink(Mutex<Vec<String>>);
    impl crate::inbox::ChangeListener for Sink {
        fn on_change(&self, change_json: String) {
            self.0.lock().unwrap().push(change_json);
        }
    }

    // Placeholder numbers only (zero-filled, or ranges reserved for fiction: +1 555-01xx,
    // +33 6 39 98, +44 7700 900).
    #[test]
    fn phones_are_written_out() {
        assert_eq!(format_phone("+41790000001"), "+41 79 000 00 01");
        assert_eq!(format_phone("+33600000012"), "+33 6 00 00 00 12");
        assert_eq!(format_phone("+14155550100"), "+1 415-555-0100");
        assert_eq!(format_phone("+4915100000001"), "+49 151 00000001");
        assert_eq!(format_phone("+447700900123"), "+44 7700 900123");
        assert_eq!(format_phone("+2348010000001"), "+234 801 000 0001");
        assert_eq!(format_phone("Ana"), "Ana");
    }

    #[test]
    fn ids_are_split() {
        assert_eq!(split_user("@snapchat_0a1b-2c:omni.local"), Some(("snapchat", "0a1b-2c")));
        assert_eq!(split_user("@whatsapp_4179_s.whatsapp.net:omni.local"), Some(("whatsapp", "4179_s.whatsapp.net")));
        assert_eq!(split_user("nobody"), None);
    }

    #[test]
    fn one_fallback_never_an_id() {
        let sink = Arc::new(Sink(Mutex::new(vec![])));
        let inbox = Inbox::in_memory(sink.clone()).unwrap();
        let (room, _) = inbox.room_for("snapchat", "me", "group", false, "Group");
        let snap = Inbox::user_id("snapchat", "6f1c2a8e-0000-4000-8000-00000000abcd");
        // Nothing known: no name (the engine shows "Someone").
        assert_eq!(inbox.known_name(&room, &snap), None);
        assert_eq!(inbox.unknown_name(), "Someone");
        inbox.set_setting("locale", "fr-CH");
        assert_eq!(inbox.unknown_name(), "Quelqu’un");
        assert_eq!(inbox.you_label(), "Vous");
        // A stored name that is the ID itself, or a bare number, doesn't count.
        inbox.set_profile(&snap, &snap, "");
        assert_eq!(inbox.known_name(&room, &snap), None);
        let dc = Inbox::user_id("discord", "123456789012345678");
        inbox.set_profile(&dc, "123456789012345678", "");
        assert_eq!(inbox.known_name(&room, &dc), None);
        // Username, then name.
        inbox.db().execute("UPDATE profile SET extra='{\"username\":\"ana.b\"}' WHERE user_id=?", [&snap]).unwrap();
        assert_eq!(inbox.known_name(&room, &snap).as_deref(), Some("ana.b"));
        inbox.set_member(&room, &snap, "Ana", "");
        assert_eq!(inbox.known_name(&room, &snap).as_deref(), Some("Ana"));
        // The name another chat knows them by.
        let (other, _) = inbox.room_for("snapchat", "me", "dm", true, "");
        assert_eq!(inbox.known_name(&other, &snap).as_deref(), Some("Ana"));
        // Phone numbers, written out: WhatsApp's from the ID, a stored "+…" name, a LID's own.
        let wa = Inbox::user_id("whatsapp", "41790000001@s.whatsapp.net");
        assert_eq!(inbox.known_name(&room, &wa).as_deref(), Some("+41 79 000 00 01"));
        inbox.set_profile(&wa, "+41790000001", "");
        assert_eq!(inbox.known_name(&room, &wa).as_deref(), Some("+41 79 000 00 01"));
        let lid = Inbox::user_id("whatsapp", "987654321@lid");
        assert_eq!(inbox.known_name(&room, &lid), None);
        // SMS: a short code is the sender's name there.
        let sms = Inbox::user_id("sms", "724");
        inbox.set_profile(&sms, "724", "");
        assert_eq!(inbox.known_name(&room, &sms).as_deref(), Some("724"));
    }

    #[test]
    fn notices_name_others_never_the_user() {
        let dir = std::env::temp_dir().join(format!("omnicore-names-{}-{:?}", std::process::id(), std::thread::current().id()));
        let e = Engine::open(dir.to_string_lossy().into(), Arc::new(Sink(Mutex::new(vec![])))).unwrap();
        e.inbox.set_setting("locale", "fr-FR");
        let (room, _) = e.inbox.room_for("snapchat", "me", "group", false, "Group");
        let ana = Inbox::user_id("snapchat", "6f1c2a8e-0000-4000-8000-00000000abcd");
        e.inbox.set_member(&room, &ana, "Ana", "");
        // The user, as a sender: "You" in the app's language.
        assert_eq!(e.display_name(&room, ME), "Vous");
        // Someone else concerned: named. The user concerned: no name, the app says "you".
        let mut c = serde_json::json!({ NOTICE: { "kind": "member_added", "target": ana } });
        e.notice_names(&room, &mut c);
        assert_eq!(c[NOTICE]["target_name"], "Ana");
        let mut c = serde_json::json!({ NOTICE: { "kind": "member_added", "target": ME, "target_name": "You" } });
        e.notice_names(&room, &mut c);
        assert!(c[NOTICE].get("target_name").is_none());
        drop(e);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn learned_names_redraw_their_chats() {
        let sink = Arc::new(Sink(Mutex::new(vec![])));
        let inbox = Inbox::in_memory(sink.clone()).unwrap();
        let (dm, _) = inbox.room_for("snapchat", "me", "dm", true, "");
        let user = Inbox::user_id("snapchat", "6f1c2a8e-0000-4000-8000-00000000abcd");
        inbox.set_member(&dm, &user, "", "");
        sink.0.lock().unwrap().clear();
        inbox.set_profile(&user, "Ana", "");
        inbox.names_learned("snapchat", std::slice::from_ref(&user));
        let changes = sink.0.lock().unwrap().join("\n");
        assert!(changes.contains("\"kind\":\"profile\"") && changes.contains(&dm));
        let name: String = inbox.db().query_row("SELECT name FROM room WHERE room_id=?", [&dm], |r| r.get(0)).unwrap();
        assert_eq!(name, "Ana", "an unnamed one-to-one chat takes the name");
    }

    fn msg<'a>(room: &'a str, id: &'a str, from: &'a str, ts: i64, content: serde_json::Value, live: bool) -> crate::inbox::NewMessage<'a> {
        crate::inbox::NewMessage { room, remote_id: id, remote_sender: from, mine: false, ts, content, status: "", live }
    }

    fn room_row(inbox: &Inbox, room: &str) -> (String, i64, i64, String) {
        inbox.db().query_row("SELECT last_event, last_ts, unread, name FROM room WHERE room_id=?", [room], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).unwrap()
    }

    #[test]
    fn hidden_statuses_neither_move_nor_notify() {
        let sink = Arc::new(Sink(Mutex::new(vec![])));
        let inbox = Inbox::in_memory(sink.clone()).unwrap();
        let (group, _) = inbox.room_for("snapchat", "me", "g1", false, "Group");
        let ev = inbox.add_message("snapchat", msg(&group, "1", "a", 1_000, serde_json::json!({ "msgtype": "m.text", "body": "hi" }), true)).unwrap();
        let before = room_row(&inbox, &group);
        sink.0.lock().unwrap().clear();
        // A member update Snapchat's chat doesn't show, arriving live: stored once, nothing else.
        let hidden = serde_json::json!({ "msgtype": "m.notice", "body": "", (crate::inbox::HIDDEN): "snapchat.group.members" });
        let h = inbox.add_message("snapchat", msg(&group, "2", "b", 9_000, hidden.clone(), true)).unwrap();
        assert!(inbox.add_message("snapchat", msg(&group, "2", "b", 9_000, hidden, true)).is_none(), "stored once");
        assert_eq!(room_row(&inbox, &group), before, "the chat neither moves up nor counts it");
        assert_eq!((before.0.as_str(), before.1), (ev.as_str(), 1_000));
        assert!(sink.0.lock().unwrap().is_empty(), "no event, no notification");
        let in_hidden: bool = inbox.db().query_row("SELECT EXISTS(SELECT 1 FROM hidden WHERE event_id=?)", [&h], |r| r.get(0)).unwrap();
        assert!(in_hidden);
    }

    #[test]
    fn older_rows_are_repaired_once() {
        let sink = Arc::new(Sink(Mutex::new(vec![])));
        let inbox = Inbox::in_memory(sink.clone()).unwrap();
        // A Snapchat group where an older version showed a member update as the last line.
        let (group, _) = inbox.room_for("snapchat", "me", "g1", false, "Group");
        let text = inbox.add_message("snapchat", msg(&group, "1", "a", 1_000, serde_json::json!({ "msgtype": "m.text", "body": "hi" }), false)).unwrap();
        let shot = inbox.add_message("snapchat", msg(&group, "2", "a", 2_000, serde_json::json!({ "msgtype": "m.notice", "body": "Took a screenshot of chat!" }), false)).unwrap();
        let old = inbox.add_message("snapchat", msg(&group, "3", "b", 9_000, serde_json::json!({ "msgtype": "m.notice", "body": "Updated group members" }), true)).unwrap();
        assert_eq!(room_row(&inbox, &group).0, old);
        // A one-to-one chat named by its person's ID, whose name is now known.
        let (dm, _) = inbox.room_for("snapchat", "me", "d1", true, "");
        let user = Inbox::user_id("snapchat", "6f1c2a8e-0000-4000-8000-00000000abcd");
        inbox.db().execute("UPDATE room SET name=? WHERE room_id=?", params![user, dm]).unwrap();
        inbox.set_member(&dm, &user, "", "");
        inbox.db().execute("INSERT OR REPLACE INTO profile (user_id, displayname) VALUES (?1, ?1)", [&user]).unwrap();
        inbox.set_member(&group, &user, "Ana", "");
        // A Discord group's line of an older version.
        let (dc, _) = inbox.room_for("discord", "me", "c1", false, "Friends");
        let added = inbox.add_message("discord", msg(&dc, "1", "5", 3_000, serde_json::json!({ "msgtype": "m.notice", "body": "added someone to the group" }), false)).unwrap();

        inbox.repair_names_and_notices();
        let (last, ts, _, _) = room_row(&inbox, &group);
        assert_eq!((last.as_str(), ts), (shot.as_str(), 2_000), "back to its last shown line");
        let hidden: Vec<String> = inbox.db().prepare("SELECT event_id FROM hidden").unwrap().query_map([], |r| r.get(0)).unwrap().flatten().collect();
        assert_eq!(hidden, vec![old.clone()]);
        assert!(!hidden.contains(&text));
        assert_eq!(room_row(&inbox, &dm).3, "Ana", "the chat takes its person's name");
        let profile: String = inbox.db().query_row("SELECT displayname FROM profile WHERE user_id=?", [&user], |r| r.get(0)).unwrap();
        assert_eq!(profile, "", "an ID is no name");
        let c: String = inbox.db().query_row("SELECT content FROM event WHERE event_id=?", [&added], |r| r.get(0)).unwrap();
        let c: serde_json::Value = serde_json::from_str(&c).unwrap();
        assert_eq!((c["body"].as_str(), c[NOTICE]["kind"].as_str()), (Some("Added a member"), Some("member_added")));
        // Once: a later run leaves what is stored then alone.
        let later = inbox.add_message("snapchat", msg(&group, "4", "b", 10_000, serde_json::json!({ "msgtype": "m.notice", "body": "Updated group members" }), false)).unwrap();
        inbox.repair_names_and_notices();
        let n: i64 = inbox.db().query_row("SELECT COUNT(*) FROM hidden WHERE event_id=?", [&later], |r| r.get(0)).unwrap();
        assert_eq!(n, 0);
    }

}
