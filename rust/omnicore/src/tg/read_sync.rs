//! Read state from the account's other devices: a chat read in Telegram on the phone (or on
//! another computer) is read here too, up to where it was read there, with Telegram's own
//! count of what is left; "Mark as unread" goes both ways (`updateDialogUnreadMark`,
//! `messages.markDialogUnread`).

use grammers_client::session::types::PeerId;
use grammers_client::tl;

use super::groups::channel_remote;
use super::{Tg, remote_id, topic_portal};

/// What an update says of the account's own reading.
#[derive(Debug, PartialEq)]
pub(super) enum OwnRead {
    /// Read up to message `max_id`; `left`: Telegram's count of unread messages after it
    /// (None: not given, as for a forum topic's read).
    Upto { remote: String, max_id: i32, left: Option<i32> },
    /// Marked unread (or no longer) on another device.
    Mark { remote: String, unread: bool },
}

/// The account's own reading in a raw update, if that is what it is.
pub(super) fn own_read(u: &tl::enums::Update) -> Option<OwnRead> {
    use tl::enums::Update as U;
    match u {
        U::ReadHistoryInbox(r) => {
            let chat = remote_id(PeerId::from(r.peer.clone()));
            let remote = match r.top_msg_id {
                Some(top) => topic_portal(&chat, top),
                None => chat,
            };
            Some(OwnRead::Upto { remote, max_id: r.max_id, left: Some(r.still_unread_count) })
        }
        // Supergroups and channels: their own update.
        U::ReadChannelInbox(r) => Some(OwnRead::Upto { remote: channel_remote(r.channel_id), max_id: r.max_id, left: Some(r.still_unread_count) }),
        // A forum topic (or a channel post's comments).
        U::ReadChannelDiscussionInbox(r) => {
            let remote = topic_portal(&channel_remote(r.channel_id), r.top_msg_id);
            remote.contains('/').then_some(OwnRead::Upto { remote, max_id: r.read_max_id, left: None })
        }
        U::DialogUnreadMark(m) if m.saved_peer_id.is_none() => match &m.peer {
            tl::enums::DialogPeer::Peer(p) => Some(OwnRead::Mark { remote: remote_id(PeerId::from(p.peer.clone())), unread: m.unread }),
            _ => None,
        },
        _ => None,
    }
}

impl Tg {
    /// Applies the account's own reading from another device to its chat here.
    pub(super) fn apply_own_read(&self, read: OwnRead) {
        match read {
            OwnRead::Upto { remote, max_id, left } => {
                let Some(room) = self.room_of_remote(&remote) else { return };
                // Up to that message (when it is here), then Telegram's own count of the rest.
                let latest: i64 = self
                    .inbox
                    .db()
                    .query_row("SELECT COALESCE(MAX(CAST(remote_id AS INTEGER)), 0) FROM rs_message WHERE room_id=?", [&room], |x| x.get(0))
                    .unwrap_or(0);
                if let Some(ts) = self.inbox.newest_ts_of(&room, &[max_id.to_string()]) {
                    self.inbox.read_elsewhere(&room, ts, false);
                }
                match left {
                    Some(n) => {
                        self.inbox.unread_from_network(&room, n as i64, None);
                    }
                    None if max_id as i64 >= latest => {
                        self.inbox.unread_from_network(&room, 0, None);
                    }
                    None => {}
                }
            }
            OwnRead::Mark { remote, unread } => {
                if let Some(room) = self.room_of_remote(&remote) {
                    self.inbox.marked_unread_elsewhere(&room, unread);
                }
            }
        }
    }

    /// "Mark as unread" (or its end) told to Telegram, so the phone shows it too. A forum
    /// topic has no mark of its own there.
    pub async fn set_unread_mark(&self, remote: &str, unread: bool) {
        if remote.contains('/') {
            return;
        }
        let (Ok(client), Ok(peer)) = (self.client(), self.peer(remote).await) else { return };
        let req = tl::functions::messages::MarkDialogUnread {
            unread,
            parent_peer: None,
            peer: tl::enums::InputDialogPeer::Peer(tl::types::InputDialogPeer { peer: (&peer).into() }),
        };
        if let Err(e) = client.invoke(&req).await {
            log::info!("telegram unread mark: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tl::enums::{Peer, Update as U};

    #[test]
    fn reads_on_other_devices() {
        let u = U::ReadHistoryInbox(tl::types::UpdateReadHistoryInbox {
            folder_id: None,
            peer: Peer::User(tl::types::PeerUser { user_id: 777 }),
            top_msg_id: None,
            max_id: 42,
            still_unread_count: 3,
            pts: 1,
            pts_count: 1,
        });
        assert_eq!(own_read(&u), Some(OwnRead::Upto { remote: "777".into(), max_id: 42, left: Some(3) }));
        let u = U::ReadChannelInbox(tl::types::UpdateReadChannelInbox { folder_id: None, channel_id: 55, max_id: 9, still_unread_count: 0, pts: 1 });
        assert_eq!(own_read(&u), Some(OwnRead::Upto { remote: "-1000000000055".into(), max_id: 9, left: Some(0) }));
        let u = U::ReadChannelDiscussionInbox(tl::types::UpdateReadChannelDiscussionInbox { channel_id: 55, top_msg_id: 7, read_max_id: 20, broadcast_id: None, broadcast_post: None });
        assert_eq!(own_read(&u), Some(OwnRead::Upto { remote: "-1000000000055/7".into(), max_id: 20, left: None }));
        // The General topic is the group's own chat: its read comes as ReadChannelInbox.
        let u = U::ReadChannelDiscussionInbox(tl::types::UpdateReadChannelDiscussionInbox { channel_id: 55, top_msg_id: 1, read_max_id: 20, broadcast_id: None, broadcast_post: None });
        assert_eq!(own_read(&u), None);
    }

    #[test]
    fn unread_marks_from_other_devices() {
        let u = U::DialogUnreadMark(tl::types::UpdateDialogUnreadMark {
            unread: true,
            peer: tl::enums::DialogPeer::Peer(tl::types::DialogPeer { peer: Peer::Channel(tl::types::PeerChannel { channel_id: 1_234_567_890 }) }),
            saved_peer_id: None,
        });
        assert_eq!(own_read(&u), Some(OwnRead::Mark { remote: "-1001234567890".into(), unread: true }));
        let u = U::DialogUnreadMark(tl::types::UpdateDialogUnreadMark {
            unread: false,
            peer: tl::enums::DialogPeer::Peer(tl::types::DialogPeer { peer: Peer::User(tl::types::PeerUser { user_id: 777 }) }),
            saved_peer_id: None,
        });
        assert_eq!(own_read(&u), Some(OwnRead::Mark { remote: "777".into(), unread: false }));
    }
}
