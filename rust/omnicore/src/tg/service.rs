//! Telegram's service messages as the chat's system lines: who was added, joined, left or was
//! removed, a new name or picture, a pin, a call, the timer of disappearing messages. The
//! kinds are the app's own (`com.omnichat.notice`, see names.rs and SystemNotice.kt), so the
//! lines read the same as on the other networks. Gifts, boosts, themes, screenshots and the
//! like stay hidden (None), as before.

use grammers_client::tl;
use serde_json::{Value, json};

use crate::inbox::{Inbox, ME};

use super::NET;

/// The app's ID of a Telegram user (the user themselves: [ME]).
fn uid(user: i64, me: &str) -> String {
    let id = user.to_string();
    if id == me { ME.to_string() } else { Inbox::user_id(NET, &id) }
}

fn line(kind: &str, body: &str, extra: Option<(&str, Value)>) -> Value {
    let mut n = json!({ "kind": kind });
    if let Some((k, v)) = extra {
        n[k] = v;
    }
    json!({ "msgtype": "m.notice", "body": body, (crate::names::NOTICE): n })
}

/// The timer's line, in the words the app already has.
fn timer_line(period: i32) -> &'static str {
    match period {
        0 => "Disappearing messages turned off",
        86_400 => "Disappearing messages set to 1 day",
        604_800 => "Disappearing messages set to 1 week",
        _ => "Disappearing messages timer changed",
    }
}

/// The line of a service message sent by `sender` (a user ID, "" when unknown), `me` the
/// account's own ID.
pub(crate) fn notice(action: &tl::enums::MessageAction, sender: &str, me: &str) -> Option<Value> {
    use tl::enums::MessageAction as A;
    Some(match action {
        // Joining a public group comes as adding oneself.
        A::ChatAddUser(a) if a.users.len() == 1 && a.users[0].to_string() == sender => line("member_joined", "Joined the group", None),
        A::ChatAddUser(a) => {
            let target = (a.users.len() == 1).then(|| json!(uid(a.users[0], me)));
            line("member_added", "Added a member", target.map(|t| ("target", t)))
        }
        A::ChatJoinedByLink(_) | A::ChatJoinedByRequest => line("member_joined", "Joined the group", None),
        A::ChatDeleteUser(d) if d.user_id.to_string() == sender => line("member_left", "Left the group", None),
        A::ChatDeleteUser(d) => line("member_removed", "Removed a member", Some(("target", json!(uid(d.user_id, me))))),
        A::ChatEditTitle(t) => line("group_renamed", "Changed the group name", Some(("text", json!(t.title)))),
        A::ChatEditPhoto(_) | A::ChatDeletePhoto => line("group_icon", "Changed the group icon", None),
        A::GroupCall(_) => line("call_started", "Started a call", None),
        // The message pinned is what this line answers (store() links it).
        A::PinMessage => json!({ "msgtype": "m.notice", "body": "Pinned a message" }),
        A::PhoneCall(c) => {
            let missed = c.duration.is_none()
                || matches!(c.reason, Some(tl::enums::PhoneCallDiscardReason::Missed | tl::enums::PhoneCallDiscardReason::Busy));
            let body = match (missed, c.video) {
                (true, true) => "Missed video call",
                (true, false) => "Missed voice call",
                (false, true) => "Video call ended",
                (false, false) => "Voice call ended",
            };
            json!({ "msgtype": "m.notice", "body": body })
        }
        A::SetMessagesTtl(t) => json!({ "msgtype": "m.notice", "body": timer_line(t.period) }),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::names::NOTICE;
    use tl::enums::MessageAction as A;

    #[test]
    fn members_coming_and_going() {
        let add = A::ChatAddUser(tl::types::MessageActionChatAddUser { users: vec![7] });
        let c = notice(&add, "5", "9").unwrap();
        assert_eq!(c[NOTICE]["kind"], "member_added");
        assert_eq!(c[NOTICE]["target"], Inbox::user_id(NET, "7"));
        // Adding oneself is joining.
        assert_eq!(notice(&add, "7", "9").unwrap()[NOTICE]["kind"], "member_joined");
        // The user added: "you".
        assert_eq!(notice(&add, "5", "7").unwrap()[NOTICE]["target"], ME);
        let link = A::ChatJoinedByLink(tl::types::MessageActionChatJoinedByLink { inviter_id: 5 });
        assert_eq!(notice(&link, "7", "9").unwrap()[NOTICE]["kind"], "member_joined");
        let del = |u| A::ChatDeleteUser(tl::types::MessageActionChatDeleteUser { user_id: u });
        assert_eq!(notice(&del(7), "7", "9").unwrap()[NOTICE]["kind"], "member_left");
        let c = notice(&del(7), "5", "9").unwrap();
        assert_eq!((c[NOTICE]["kind"].as_str(), c["body"].as_str()), (Some("member_removed"), Some("Removed a member")));
    }

    #[test]
    fn group_changes_pins_calls_and_timers() {
        let t = notice(&A::ChatEditTitle(tl::types::MessageActionChatEditTitle { title: "Team".into() }), "5", "9").unwrap();
        assert_eq!((t[NOTICE]["kind"].as_str(), t[NOTICE]["text"].as_str()), (Some("group_renamed"), Some("Team")));
        assert_eq!(notice(&A::ChatDeletePhoto, "5", "9").unwrap()[NOTICE]["kind"], "group_icon");
        assert_eq!(notice(&A::PinMessage, "5", "9").unwrap()["body"], "Pinned a message");
        let call = |duration, reason, video| {
            A::PhoneCall(tl::types::MessageActionPhoneCall { video, call_id: 1, reason, duration })
        };
        assert_eq!(notice(&call(None, Some(tl::enums::PhoneCallDiscardReason::Missed), false), "5", "9").unwrap()["body"], "Missed voice call");
        assert_eq!(notice(&call(Some(30), Some(tl::enums::PhoneCallDiscardReason::Hangup), true), "5", "9").unwrap()["body"], "Video call ended");
        let ttl = |period| A::SetMessagesTtl(tl::types::MessageActionSetMessagesTtl { period, auto_setting_from: None });
        assert_eq!(notice(&ttl(0), "5", "9").unwrap()["body"], "Disappearing messages turned off");
        assert_eq!(notice(&ttl(604_800), "5", "9").unwrap()["body"], "Disappearing messages set to 1 week");
        assert_eq!(notice(&ttl(2_678_400), "5", "9").unwrap()["body"], "Disappearing messages timer changed");
        assert!(notice(&A::ScreenshotTaken, "5", "9").is_none());
    }
}
