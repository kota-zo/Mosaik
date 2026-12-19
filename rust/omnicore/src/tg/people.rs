//! Finding people on Telegram to start a chat: by phone number (`contacts.resolvePhone`), by
//! user ID (people this session already knows), by username or t.me link
//! (`contacts.resolveUsername`), the account's own contact list (`contacts.getContacts`) and a
//! search of Telegram (`contacts.search`), as the bridge's start-chat flows do.

use grammers_client::peer::{Peer, User};
use grammers_client::session::Session;
use grammers_client::session::types::{PeerId, PeerInfo};
use grammers_client::tl;
use serde_json::{Value, json};

use crate::inbox::Inbox;

use super::{NET, R, Tg, err, remote_id};

/// What the user typed to start a chat.
#[derive(Debug, PartialEq)]
pub(crate) enum Who {
    /// Digits of an international number (no "+").
    Phone(String),
    Id(i64),
    Username(String),
}

/// A phone number ("+33 6 12…", "tel:+33…"), a user ID ("12345", "@telegram_12345:omni.local"),
/// or a username ("@name", "name", "t.me/name", "https://t.me/name"); None for anything else.
pub(crate) fn parse_who(s: &str) -> Option<Who> {
    let s = s.trim();
    if let Some((net, remote)) = crate::names::split_user(s).filter(|(n, _)| *n == NET) {
        let _ = net;
        return remote.parse().ok().filter(|id| *id > 0).map(Who::Id);
    }
    let s = s.strip_prefix("tel:").unwrap_or(s);
    if let Some(rest) = s.strip_prefix('+') {
        let digits: String = rest.chars().filter(|c| c.is_ascii_digit()).collect();
        let only_number = rest.chars().all(|c| c.is_ascii_digit() || " -().".contains(c));
        return (only_number && (7..=15).contains(&digits.len())).then_some(Who::Phone(digits));
    }
    if let Ok(id) = s.parse::<i64>() {
        return (id > 0).then_some(Who::Id(id));
    }
    let name = ["https://t.me/", "http://t.me/", "t.me/", "https://telegram.me/", "telegram.me/", "@"]
        .iter()
        .find_map(|p| s.strip_prefix(p))
        .unwrap_or(s)
        .trim_end_matches('/');
    let ok = name.len() >= 4
        && name.len() <= 32
        && name.starts_with(|c: char| c.is_ascii_alphabetic())
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !name.ends_with('_')
        && !name.contains("__");
    ok.then(|| Who::Username(name.to_string()))
}

impl Tg {
    /// A person of Telegram's answer, kept in the session (to send to them at once).
    async fn keep_user(&self, client: &grammers_client::Client, raw: tl::enums::User) -> Option<User> {
        if matches!(raw, tl::enums::User::Empty(_)) {
            return None;
        }
        let user = User::from_raw(client, raw);
        if let Some(session) = self.lock().session.clone() {
            let _ = session.cache_peer(PeerInfo::from(user.clone())).await;
        }
        Some(user)
    }

    /// Opens a chat with someone: a phone number, a user ID already known here, a @username
    /// or a t.me link.
    pub async fn resolve(&self, who: &str) -> R<String> {
        let client = self.ready_client()?;
        match parse_who(who) {
            Some(Who::Phone(digits)) => {
                let res = client.invoke(&tl::functions::contacts::ResolvePhone { phone: digits }).await;
                let tl::enums::contacts::ResolvedPeer::Peer(r) = match res {
                    Ok(r) => r,
                    Err(e) if e.is("PHONE_NOT_OCCUPIED") || e.is("PHONE_NUMBER_INVALID") => return Err(err("No Telegram account has this number.")),
                    Err(e) if e.is("FLOOD_WAIT") || e.to_string().contains("FLOOD") => return Err(err("Too many number lookups. Wait a moment, then try again.")),
                    Err(e) => return Err(err(e)),
                };
                let id = PeerId::from(r.peer);
                for u in r.users {
                    let raw_id = match &u {
                        tl::enums::User::User(x) => x.id,
                        tl::enums::User::Empty(x) => x.id,
                    };
                    if id.bare_id() == Some(raw_id)
                        && let Some(user) = self.keep_user(&client, u).await {
                            return Ok(self.room(&Peer::User(user)));
                        }
                }
                Err(err("No Telegram account has this number."))
            }
            Some(Who::Id(id)) => {
                if let Some(room) = self.room_of_remote(&id.to_string()) {
                    return Ok(room);
                }
                // Known to this session (a group's member, a contact): its access hash is here.
                let peer = self.peer(&id.to_string()).await.map_err(|_| err("this person is not known here yet"))?;
                let users = client.invoke(&tl::functions::users::GetUsers { id: vec![tl::enums::InputUser::from(&peer)] }).await.map_err(err)?;
                let raw = users.into_iter().next().ok_or_else(|| err("this person is not known here yet"))?;
                let user = self.keep_user(&client, raw).await.ok_or_else(|| err("this person is not known here yet"))?;
                Ok(self.room(&Peer::User(user)))
            }
            Some(Who::Username(name)) => {
                let peer = client.resolve_username(&name).await.map_err(err)?.ok_or_else(|| err("no Telegram account with this username"))?;
                Ok(self.room(&peer))
            }
            None => Err(err("no Telegram account with this username")),
        }
    }

    /// A person as the app lists people (as `known_people` does).
    fn person_out(&self, u: &User) -> Option<Value> {
        let tl::enums::User::User(x) = &u.raw else { return None };
        if x.deleted || x.is_self {
            return None;
        }
        let id = remote_id(u.id());
        let mut ids = vec![];
        if let Some(phone) = x.phone.as_ref().filter(|p| !p.is_empty()) {
            ids.push(format!("tel:+{phone}"));
        }
        if let Some(name) = u.username() {
            ids.push(format!("@{name}"));
        }
        let name = u.full_name();
        let room = self.room_of_remote(&id);
        Some(json!({
            "id": id, "name": if name.trim().is_empty() { u.username().map(|n| format!("@{n}")).unwrap_or_default() } else { name },
            "avatar_url": "", "identifiers": ids, "mxid": Inbox::user_id(NET, &id), "dm_room_mxid": room,
        }))
    }

    /// The account's contacts on Telegram.
    pub async fn contacts(&self) -> R<Vec<Value>> {
        let client = self.ready_client()?;
        let res = client.invoke(&tl::functions::contacts::GetContacts { hash: 0 }).await.map_err(err)?;
        let tl::enums::contacts::Contacts::Contacts(c) = res else { return Ok(vec![]) };
        let mut out = vec![];
        for raw in c.users {
            if let Some(u) = self.keep_user(&client, raw).await
                && let Some(p) = self.person_out(&u) {
                    out.push(p);
                }
        }
        Ok(out)
    }

    /// People found on Telegram by name or username (the contacts first, then the others).
    pub async fn search_people(&self, query: &str) -> R<Vec<Value>> {
        let q = query.trim().trim_start_matches('@');
        if q.chars().count() < 2 {
            return Ok(vec![]);
        }
        let client = self.ready_client()?;
        let tl::enums::contacts::Found::Found(f) = client.invoke(&tl::functions::contacts::Search { broadcasts: false, bots: false, q: q.to_string(), limit: 20 }).await.map_err(err)?;
        let order: Vec<PeerId> = f.my_results.into_iter().chain(f.results).map(PeerId::from).collect();
        let mut users = vec![];
        for raw in f.users {
            if let Some(u) = self.keep_user(&client, raw).await {
                users.push(u);
            }
        }
        Ok(order.iter().filter_map(|id| users.iter().find(|u| u.id() == *id)).filter_map(|u| self.person_out(u)).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_was_typed_to_start_a_chat() {
        assert_eq!(parse_who("+33 6 12 34 56 78"), Some(Who::Phone("33612345678".into())));
        assert_eq!(parse_who("tel:+33612345678"), Some(Who::Phone("33612345678".into())));
        assert_eq!(parse_who("+12"), None);
        assert_eq!(parse_who("123456789"), Some(Who::Id(123456789)));
        assert_eq!(parse_who("@telegram_777:omni.local"), Some(Who::Id(777)));
        assert_eq!(parse_who("-100123"), None);
        assert_eq!(parse_who("@durov"), Some(Who::Username("durov".into())));
        assert_eq!(parse_who("https://t.me/durov/"), Some(Who::Username("durov".into())));
        assert_eq!(parse_who("t.me/some_name"), Some(Who::Username("some_name".into())));
        assert_eq!(parse_who("bad__name"), None);
        assert_eq!(parse_who("name_"), None);
        assert_eq!(parse_who("hello there"), None);
        assert_eq!(parse_who("@whatsapp_33612:omni.local").is_some(), false);
    }
}
