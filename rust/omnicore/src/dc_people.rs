//! People and groups changing while connected: someone added to or removed from a group
//! conversation (CHANNEL_RECIPIENT_ADD / _REMOVE), a group left or closed on another device
//! (CHANNEL_DELETE without a server), the nickname the user gave a friend, which names the
//! direct chat with them as in Discord (READY `relationships`, RELATIONSHIP_ADD / _UPDATE /
//! _REMOVE), and a server's roles (GUILD_ROLE_CREATE / _UPDATE / _DELETE: their names and
//! colours in mentions, their permissions for which channels show).
//!
//! Written from the gateway events as Discord sends them to a user account.

use serde_json::Value;

use super::{Dc, NET};
use crate::inbox::{Inbox, ME};

impl Dc {
    /// The friend nicknames of READY's `relationships` (user → nickname).
    pub(super) fn nicknames_from_ready(&self, list: &Value) {
        let mut n = self.nicks.lock().unwrap_or_else(|e| e.into_inner());
        n.clear();
        for r in list.as_array().into_iter().flatten() {
            let id = r["id"].as_str().or(r["user_id"].as_str()).or(r["user"]["id"].as_str());
            if let (Some(id), Some(nick)) = (id, r["nickname"].as_str().filter(|s| !s.is_empty())) {
                n.insert(id.to_string(), nick.to_string());
            }
        }
    }

    /// The nickname the user gave this person, if any.
    pub(super) fn nickname(&self, user: &str) -> Option<String> {
        self.nicks.lock().unwrap_or_else(|e| e.into_inner()).get(user).cloned()
    }

    /// A relationship added, changed or removed: the direct chat with that person takes the
    /// nickname, or their own name again.
    pub(super) fn on_relationship(&self, t: &str, d: &Value) {
        let Some(id) = d["id"].as_str().or(d["user"]["id"].as_str()) else { return };
        let nick = if t == "RELATIONSHIP_REMOVE" { None } else { d["nickname"].as_str().filter(|s| !s.is_empty()).map(String::from) };
        {
            let mut n = self.nicks.lock().unwrap_or_else(|e| e.into_inner());
            match &nick {
                Some(v) => n.insert(id.to_string(), v.clone()),
                None => n.remove(id),
            };
        }
        if d["user"].is_object() {
            self.profile(&d["user"]);
        }
        let uid = Inbox::user_id(NET, id);
        let me = self.me().unwrap_or_default();
        let rooms: Vec<(String, String)> = {
            let db = self.inbox.db();
            let Ok(mut st) = db.prepare(
                "SELECT r.room_id, COALESCE(NULLIF(m.displayname, ''), p.displayname, '') FROM room r JOIN member m ON m.room_id=r.room_id
                 LEFT JOIN profile p ON p.user_id=m.user_id WHERE r.network=?1 AND r.login_id=?2 AND r.is_dm=1 AND m.user_id=?3",
            ) else { return };
            st.query_map(rusqlite::params![NET, me, uid], |r| Ok((r.get(0)?, r.get(1)?))).map(|rows| rows.flatten().collect()).unwrap_or_default()
        };
        for (room, own) in rooms {
            let name = nick.clone().unwrap_or(own);
            if !name.is_empty() {
                self.inbox.set_room_field(&room, "name", &name);
            }
        }
    }

    /// Someone added to a group conversation, or removed from it (or who left).
    pub(super) fn on_recipient(&self, t: &str, d: &Value) {
        let channel = d["channel_id"].as_str().unwrap_or_default();
        let Some(room) = self.room_of_channel(channel) else { return };
        let u = &d["user"];
        let Some(id) = u["id"].as_str() else { return };
        let mine = Some(id.to_string()) == self.me();
        let uid = if mine { ME.to_string() } else { self.profile(u) };
        if t == "CHANNEL_RECIPIENT_ADD" {
            let name = u["global_name"].as_str().filter(|s| !s.is_empty()).or(u["username"].as_str()).unwrap_or_default();
            self.inbox.set_member(&room, &uid, name, "");
            let _ = self.inbox.db().execute("UPDATE member SET membership='join' WHERE room_id=? AND user_id=?", rusqlite::params![room, uid]);
        } else {
            let _ = self.inbox.db().execute("UPDATE member SET membership='leave' WHERE room_id=? AND user_id=?", rusqlite::params![room, uid]);
        }
        self.inbox.emit("room", &room, "", NET, None);
    }

    /// A group conversation gone for the user (left on another device, or removed): the
    /// chat stays with its messages, the user no longer in it, as when leaving here. A
    /// direct chat closed elsewhere is only hidden from Discord's list: it stays here.
    pub(super) fn on_private_channel_delete(&self, d: &Value) {
        if d["type"].as_i64() != Some(3) {
            return;
        }
        let Some(room) = self.room_of_channel(d["id"].as_str().unwrap_or_default()) else { return };
        let _ = self.inbox.db().execute("UPDATE member SET membership='leave' WHERE room_id=? AND user_id=?", rusqlite::params![room, ME]);
        self.inbox.emit("room", &room, "", NET, None);
    }

    /// A server's role created, changed or deleted.
    pub(super) fn on_role(&self, t: &str, d: &Value) {
        let Some(gid) = d["guild_id"].as_str() else { return };
        let found = {
            let mut g = self.guilds.lock().unwrap_or_else(|e| e.into_inner());
            match g.guilds.get_mut(gid) {
                Some(guild) => {
                    if t == "GUILD_ROLE_DELETE" {
                        if let Some(id) = d["role_id"].as_str() {
                            guild.roles.remove(id);
                        }
                    } else if let Some((id, role)) = crate::dc_guild::role_of(&d["role"]) {
                        guild.roles.insert(id, role);
                    }
                    true
                }
                None => false,
            }
        };
        // New permissions can open channels.
        if found {
            self.materialize(Some(gid));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::{Arc, Mutex};

    struct Sink(Mutex<Vec<String>>);
    impl crate::inbox::ChangeListener for Sink {
        fn on_change(&self, change_json: String) {
            self.0.lock().unwrap().push(change_json);
        }
    }

    #[test]
    fn nicknames_groups_and_roles_follow() {
        let dir = std::env::temp_dir().join(format!("omni-dc-people-{}", super::super::uuid4()));
        std::fs::create_dir_all(&dir).unwrap();
        let inbox = Arc::new(Inbox::open(&dir, Arc::new(Sink(Mutex::new(vec![])))).unwrap());
        inbox.set_setting("dc.me", "1");
        let dc = Dc::new(inbox.clone(), 0);
        let kim = json!({ "id": "5", "username": "kim", "global_name": "Kim" });
        let name = |room: &str| -> String { inbox.db().query_row("SELECT name FROM room WHERE room_id=?", [room], |r| r.get(0)).unwrap() };
        // A friend's nickname names the direct chat; changed, then removed.
        dc.nicknames_from_ready(&json!([{ "id": "5", "type": 1, "nickname": "Kimmy" }]));
        let dm = dc.channel_room(&json!({ "id": "20", "type": 1, "recipients": [kim] }), &[]).unwrap();
        assert_eq!(name(&dm), "Kimmy");
        dc.on_relationship("RELATIONSHIP_UPDATE", &json!({ "id": "5", "type": 1, "nickname": "K" }));
        assert_eq!(name(&dm), "K");
        dc.on_relationship("RELATIONSHIP_UPDATE", &json!({ "id": "5", "type": 1, "nickname": null }));
        assert_eq!(name(&dm), "Kim");
        // A group: someone added, then removed; the group left on another device.
        let group = dc.channel_room(&json!({ "id": "30", "type": 3, "name": "Amis", "recipients": [kim] }), &[]).unwrap();
        let state = |user: &str| -> Option<String> {
            inbox.db().query_row("SELECT membership FROM member WHERE room_id=? AND user_id=?", [&group, user], |r| r.get(0)).ok()
        };
        let lea = json!({ "id": "6", "username": "lea" });
        dc.on_recipient("CHANNEL_RECIPIENT_ADD", &json!({ "channel_id": "30", "user": lea }));
        assert_eq!(state(&Inbox::user_id(NET, "6")).as_deref(), Some("join"));
        dc.on_recipient("CHANNEL_RECIPIENT_REMOVE", &json!({ "channel_id": "30", "user": lea }));
        assert_eq!(state(&Inbox::user_id(NET, "6")).as_deref(), Some("leave"));
        inbox.set_member(&group, ME, "", "");
        dc.on_private_channel_delete(&json!({ "id": "30", "type": 3 }));
        assert_eq!(state(ME).as_deref(), Some("leave"));
        // A direct chat closed elsewhere stays.
        dc.on_private_channel_delete(&json!({ "id": "20", "type": 1 }));
        assert_eq!(name(&dm), "Kim");
        // Roles: a new one, renamed, deleted.
        dc.guilds.lock().unwrap().add_guild(&json!({ "id": "9", "name": "S", "roles": [], "channels": [] }), None);
        dc.on_role("GUILD_ROLE_CREATE", &json!({ "guild_id": "9", "role": { "id": "70", "name": "mods", "color": 255, "permissions": "0", "position": 1 } }));
        dc.on_role("GUILD_ROLE_UPDATE", &json!({ "guild_id": "9", "role": { "id": "70", "name": "admins", "color": 255, "permissions": "0", "position": 1 } }));
        assert_eq!(dc.guilds.lock().unwrap().guilds["9"].roles["70"].name, "admins");
        dc.on_role("GUILD_ROLE_DELETE", &json!({ "guild_id": "9", "role_id": "70" }));
        assert!(dc.guilds.lock().unwrap().guilds["9"].roles.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
