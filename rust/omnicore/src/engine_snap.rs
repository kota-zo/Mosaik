// Snapchat's friends, new chats and groups (snap.rs has the requests).

use serde_json::{Value, json};

use crate::accounts::Account as _;
use crate::engine::{Engine, EngineError};
use crate::inbox::{Inbox, ME};
use crate::snap::{GroupChange, NET, one_to_one_id};

type R<T> = Result<T, EngineError>;

impl Engine {
    /// The account's friends whose name or username has the text, by name.
    pub(crate) fn snap_people(&self, login_id: &str, query: &str) -> R<String> {
        let snap = self.snap.of(login_id);
        let me = snap.login_id().unwrap_or_default();
        let mut found = self.rt.block_on(async move { snap.friends().await }).map_err(EngineError::msg)?;
        let q = query.trim().to_lowercase();
        found.retain(|f| f.name.to_lowercase().contains(&q) || f.username.to_lowercase().contains(&q));
        found.sort_by_cached_key(|f| f.name.to_lowercase());
        let out: Vec<Value> = found
            .iter()
            .filter_map(|f| {
                let room = self.snap_dm(&me, &f.id);
                // The private space's people are not suggested.
                (!self.inbox.private.has(&room)).then(|| {
                    json!({ "id": f.id, "name": f.name, "avatar_url": f.avatar, "identifiers": [format!("{NET}:{}", f.username)],
                            "mxid": Inbox::user_id(NET, &f.id), "dm_room_mxid": room })
                })
            })
            .collect();
        Ok(Value::Array(out).to_string())
    }

    /// The room of the chat with someone ("" when there is none yet).
    fn snap_dm(&self, me: &str, who: &str) -> String {
        let Ok(portal) = one_to_one_id(me, who) else { return String::new() };
        self.inbox
            .db()
            .query_row("SELECT room_id FROM room WHERE network=? AND login_id=? AND portal_id=?", [NET, me, &portal], |r| r.get(0))
            .unwrap_or_default()
    }

    pub(crate) fn snap_start_chat(&self, login_id: &str, identifier: &str) -> R<String> {
        let who = person(identifier).ok_or_else(|| EngineError::msg("Not available on this network yet."))?;
        self.snap.of(login_id).open_dm(&who).map_err(EngineError::msg)
    }

    /// A new group. One person only is a one-to-one chat.
    pub(crate) fn snap_create_group(&self, login_id: &str, name: &str, participants_json: &str) -> R<String> {
        let snap = self.snap.of(login_id);
        let me = snap.login_id().unwrap_or_default();
        let people: Vec<String> = serde_json::from_str(participants_json).map_err(|e| EngineError::msg(e.to_string()))?;
        let mut ids: Vec<String> = people.iter().filter_map(|p| person(p)).filter(|id| *id != me).collect();
        ids.sort();
        ids.dedup();
        match ids.as_slice() {
            [] => Err(EngineError::msg("Not available on this network yet.")),
            [one] => snap.open_dm(one).map_err(EngineError::msg),
            _ => {
                let name = name.trim().to_string();
                self.rt.block_on(async move { snap.create_group(&name, &ids).await }).map_err(EngineError::msg)
            }
        }
    }

    /// Renames a Snapchat group; None for another network's chat.
    pub(crate) fn snap_set_room_name(&self, room_id: &str, name: &str) -> Option<R<()>> {
        let (network, _, portal) = self.inbox.portal(room_id)?;
        if network != NET {
            return None;
        }
        let old: String = self.inbox.db().query_row("SELECT name FROM room WHERE room_id=?", [room_id], |r| r.get(0)).unwrap_or_default();
        let (snap, new) = (self.snap_of(room_id), name.trim());
        let done = self.rt.block_on(async { snap.change_group(&portal, GroupChange::Rename { old: &old, new }).await });
        Some(done.map_err(EngineError::msg).map(|()| self.inbox.set_room_field(room_id, "name", new)))
    }

    /// Adds someone to a Snapchat group or leaves it; None for another network's chat. Removing
    /// someone else isn't something Snapchat's web client does.
    pub(crate) fn snap_set_membership(&self, room_id: &str, user_id: &str, membership: &str) -> Option<R<()>> {
        let (network, _, portal) = self.inbox.portal(room_id)?;
        if network != NET {
            return None;
        }
        let own = user_id.is_empty() || user_id == ME;
        let add = matches!(membership, "invite" | "join");
        let who = person(user_id);
        let one = who.as_slice();
        let change = match (own, add) {
            (true, false) if membership == "leave" => GroupChange::Leave,
            (false, true) if !one.is_empty() => GroupChange::Add(one),
            _ => return Some(Err(EngineError::msg("Not available on this network yet."))),
        };
        let snap = self.snap_of(room_id);
        if let Err(e) = self.rt.block_on(async { snap.change_group(&portal, change).await }) {
            return Some(Err(EngineError::msg(e)));
        }
        if let [id] = one {
            snap.add_member(room_id, id);
        } else {
            let _ = self.inbox.db().execute("UPDATE member SET membership='leave' WHERE room_id=? AND user_id=?", [room_id, ME]);
            let _ = self.set_archived(room_id.to_string(), true);
        }
        self.inbox.emit("room", room_id, "", NET, None);
        Some(Ok(()))
    }
}

/// The Snapchat user ID in what the apps pass: the ID itself or a member's user ID here.
fn person(identifier: &str) -> Option<String> {
    let s = identifier.trim();
    let id = if s.starts_with('@') { crate::names::split_user(s).filter(|(net, _)| *net == NET)?.1 } else { s };
    crate::snap::is_user_id(id).then(|| id.to_owned())
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_person_is_a_user_id_alone_or_as_a_member() {
        let id = "aabbccdd-0000-4000-8000-000000000002";
        assert_eq!(super::person(id).as_deref(), Some(id));
        assert_eq!(super::person(&super::Inbox::user_id(super::NET, id)).as_deref(), Some(id));
        assert_eq!(super::person("@telegram_12:omni.local"), None);
        assert_eq!(super::person("someone"), None);
    }
}
