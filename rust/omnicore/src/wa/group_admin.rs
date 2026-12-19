//! Running a WhatsApp group as one of its admins: adding people (with an invitation sent to
//! those whose privacy settings refuse being added), making them admins, who may send
//! messages or change the group's info, joining by approval, and the group's invite link.

use whatsapp_rust::prelude::{Jid, SendRequest, wa};
use whatsapp_rust::{MembershipApprovalMode, ParticipantChangeResponse};

use super::{Wa, err};
use crate::engine::EngineError;

type R<T> = Result<T, EngineError>;

/// What WhatsApp did with one person of a change.
#[derive(Debug, PartialEq)]
pub(super) enum Outcome {
    Done,
    /// They don't let others add them (error 403): an invitation to send them, with the code
    /// and expiry WhatsApp gave for it.
    Invite { code: String, expiration: u64 },
    Failed(String),
}

pub(super) fn outcome(r: &ParticipantChangeResponse) -> Outcome {
    outcome_of(r.error.as_deref(), r.add_request.as_ref().map(|a| (a.code.as_str(), a.expiration)))
}

/// The same from the answer's fields: its error code, and the add request it carries.
fn outcome_of(error: Option<&str>, add_request: Option<(&str, u64)>) -> Outcome {
    match error.filter(|e| !e.is_empty() && *e != "200") {
        None => Outcome::Done,
        Some("403") => match add_request {
            Some((code, expiration)) if !code.is_empty() => Outcome::Invite { code: code.to_string(), expiration },
            _ => Outcome::Failed("This person's privacy settings don't let you add them to groups.".into()),
        },
        // Already in the group.
        Some("409") => Outcome::Done,
        Some("408") => Outcome::Failed("This person left the group recently and can't be added again yet.".into()),
        Some(code) => {
            log::warn!("whatsapp: a group change refused (error {code})");
            Outcome::Failed("WhatsApp didn't make this change.".into())
        }
    }
}

/// The first failure of a change, if any.
pub(super) fn first_failure(rs: &[ParticipantChangeResponse]) -> R<()> {
    for r in rs {
        if let Outcome::Failed(why) = outcome(r) {
            return Err(err(why));
        }
    }
    Ok(())
}

impl Wa {
    /// Adds a person to a group. One whose settings refuse it gets the group's invitation in
    /// a private message instead, as WhatsApp's app sends it (an "add request" code).
    pub(super) async fn add_member(&self, group: &str, user: &str) -> R<()> {
        let client = self.client()?;
        let gjid = Self::jid(group)?;
        let rs = client.groups().add_participants(gjid.clone(), &[Self::jid(user)?]).await.map_err(err)?;
        for r in &rs {
            match outcome(r) {
                Outcome::Done => {}
                Outcome::Failed(why) => return Err(err(why)),
                Outcome::Invite { code, expiration } => {
                    let name: String = self
                        .room_of(group)
                        .and_then(|room| self.inbox.db().query_row("SELECT name FROM room WHERE room_id=?", [&room], |row| row.get(0)).ok())
                        .unwrap_or_default();
                    let mut g = wa::message::GroupInviteMessage::default();
                    g.group_jid = Some(group.to_string());
                    g.invite_code = Some(code);
                    g.invite_expiration = Some(expiration as i64);
                    g.group_name = Some(name);
                    let mut m = wa::Message::default();
                    m.group_invite_message = g.into();
                    let to: Jid = r.phone_number.clone().unwrap_or_else(|| r.jid.clone());
                    client.send(SendRequest::new(&to, m)).await.map_err(err)?;
                    log::info!("whatsapp: an invitation sent instead of adding someone to a group");
                }
            }
        }
        Ok(())
    }

    /// Makes a member an admin of the group, or no longer one.
    pub async fn set_group_admin(&self, group: &str, user: &str, admin: bool) -> R<()> {
        let client = self.client()?;
        let (gjid, ujid) = (Self::jid(group)?, Self::jid(user)?);
        let groups = client.groups();
        let rs = if admin { groups.promote_participants(gjid, &[ujid]).await } else { groups.demote_participants(gjid, &[ujid]).await };
        first_failure(&rs.map_err(err)?)
    }

    /// One of the group's settings: "announce" (only admins send messages), "locked" (only
    /// admins change the group's info), "approval" (admins approve who joins by link).
    pub async fn set_group_setting(&self, group: &str, setting: &str, on: bool) -> R<()> {
        let client = self.client()?;
        let gjid = Self::jid(group)?;
        let groups = client.groups();
        match setting {
            "announce" => groups.set_announce(gjid, on).await.map_err(err),
            "locked" => groups.set_locked(gjid, on).await.map_err(err),
            "approval" => groups.set_membership_approval(gjid, if on { MembershipApprovalMode::On } else { MembershipApprovalMode::Off }).await.map_err(err),
            other => Err(err(format!("unknown group setting {other}"))),
        }
    }

    /// The group's invite link; `reset` makes a new one (the old one stops working).
    pub async fn group_invite_link(&self, group: &str, reset: bool) -> R<String> {
        let client = self.client()?;
        let link = client.groups().get_invite_link(Self::jid(group)?, reset).await.map_err(err)?;
        // The server may answer with the code alone.
        Ok(if link.starts_with("https://") { link } else { format!("https://chat.whatsapp.com/{link}") })
    }

    /// The people asking to join the group (approval on): their IDs.
    pub async fn join_requests(&self, group: &str) -> R<Vec<String>> {
        let client = self.client()?;
        let rs = client.groups().get_membership_requests(Self::jid(group)?).await.map_err(err)?;
        Ok(rs.into_iter().map(|r| r.jid.to_non_ad_string()).collect())
    }

    /// Lets a person asking to join in, or turns them down.
    pub async fn answer_join_request(&self, group: &str, user: &str, approve: bool) -> R<()> {
        let client = self.client()?;
        let (gjid, ujid) = (Self::jid(group)?, Self::jid(user)?);
        let groups = client.groups();
        let rs = if approve { groups.approve_membership_requests(gjid, &[ujid]).await } else { groups.reject_membership_requests(gjid, &[ujid]).await };
        first_failure(&rs.map_err(err)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refusals_become_invitations_or_errors() {
        assert_eq!(outcome_of(None, None), Outcome::Done);
        assert_eq!(outcome_of(Some("200"), None), Outcome::Done);
        assert_eq!(outcome_of(Some("409"), None), Outcome::Done);
        assert_eq!(outcome_of(Some("403"), Some(("AbCd1234", 1_700_000_000))), Outcome::Invite { code: "AbCd1234".into(), expiration: 1_700_000_000 });
        assert!(matches!(outcome_of(Some("403"), None), Outcome::Failed(_)));
        assert!(matches!(outcome_of(Some("403"), Some(("", 0))), Outcome::Failed(_)));
        assert!(matches!(outcome_of(Some("408"), None), Outcome::Failed(_)));
        assert!(matches!(outcome_of(Some("500"), None), Outcome::Failed(_)));
    }
}
