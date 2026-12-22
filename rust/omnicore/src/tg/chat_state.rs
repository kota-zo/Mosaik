//! A chat's place and sound, both ways: muted, pinned and archived in Telegram on another
//! device (`updateNotifySettings`, `updateDialogPinned`, `updatePinnedDialogs`,
//! `updateFolderPeers`, and each dialog of the chat list at a sync) are muted, pinned and
//! archived here; the same set here goes to Telegram (`account.updateNotifySettings`,
//! `messages.toggleDialogPin`, `folders.editPeerFolders`). Archived chats are Telegram's
//! folder 1, listed at a sync on their own (the main list only names the folder).

use grammers_client::session::types::PeerId;
use grammers_client::tl;
use grammers_client::peer::{Peer, User};

use super::{Tg, remote_id};
pub(super) use crate::inbox::NetChatState;

/// Telegram's "muted for good": the largest date it takes.
const FOREVER: i32 = i32::MAX;

/// A change of a chat's state in a raw update.
#[derive(Debug, PartialEq)]
pub(super) enum StateChange {
    Muted { remote: String, until_ms: i64 },
    Pinned { remote: String, on: bool },
    /// The new order of the pinned chats of the main list: every other chat is unpinned.
    PinnedOnly(Vec<String>),
    Archived { remote: String, on: bool },
}

/// Telegram's `mute_until` (seconds) as the app keeps it: 0 not muted, -1 muted for good.
pub(super) fn mute_ms(mute_until: Option<i32>) -> i64 {
    match mute_until {
        None | Some(0) => 0,
        Some(s) if s >= FOREVER - 1 => -1,
        // A date more than ten years ahead is Telegram's way of saying "for good" too.
        Some(s) if (s as i64) > crate::inbox::now_ms() / 1000 + 10 * 365 * 86_400 => -1,
        Some(s) => s as i64 * 1000,
    }
}

/// The app's mute (0, -1 or an end in ms) as Telegram's `mute_until`.
pub(super) fn mute_until(until_ms: i64) -> i32 {
    match until_ms {
        0 => 0,
        u if u < 0 => FOREVER,
        u => (u / 1000).clamp(1, FOREVER as i64) as i32,
    }
}

fn peer_of_dialog(p: &tl::enums::DialogPeer) -> Option<String> {
    match p {
        tl::enums::DialogPeer::Peer(p) => Some(remote_id(PeerId::from(p.peer.clone()))),
        _ => None,
    }
}

/// What an update changes of a chat's state, if that is what it is.
pub(super) fn state_change(u: &tl::enums::Update) -> Option<Vec<StateChange>> {
    use tl::enums::Update as U;
    match u {
        U::NotifySettings(n) => match (&n.peer, &n.notify_settings) {
            (tl::enums::NotifyPeer::Peer(p), tl::enums::PeerNotifySettings::Settings(s)) => {
                Some(vec![StateChange::Muted { remote: remote_id(PeerId::from(p.peer.clone())), until_ms: mute_ms(s.mute_until) }])
            }
            _ => None,
        },
        // Pins of the main list only (folder 1's own pins stay in the archive).
        U::DialogPinned(d) if d.folder_id.unwrap_or(0) == 0 => Some(vec![StateChange::Pinned { remote: peer_of_dialog(&d.peer)?, on: d.pinned }]),
        U::PinnedDialogs(d) if d.folder_id.unwrap_or(0) == 0 => {
            d.order.as_ref().map(|o| vec![StateChange::PinnedOnly(o.iter().filter_map(peer_of_dialog).collect())])
        }
        U::FolderPeers(f) => Some(
            f.folder_peers
                .iter()
                .map(|fp| {
                    let tl::enums::FolderPeer::Peer(fp) = fp;
                    StateChange::Archived { remote: remote_id(PeerId::from(fp.peer.clone())), on: fp.folder_id == 1 }
                })
                .collect(),
        ),
        _ => None,
    }
}

/// A dialog's state as the chat list shows it.
pub(super) fn dialog_state(d: &tl::types::Dialog) -> NetChatState {
    let muted = match &d.notify_settings {
        tl::enums::PeerNotifySettings::Settings(s) => mute_ms(s.mute_until),
    };
    NetChatState { pinned: Some(d.pinned), archived: Some(d.folder_id == Some(1)), muted_until: Some(muted), unread_mark: Some(d.unread_mark) }
}

impl Tg {
    /// Applies a state change made in Telegram on another device.
    pub(super) fn apply_state(&self, changes: Vec<StateChange>) {
        for c in changes {
            match c {
                StateChange::Muted { remote, until_ms } => {
                    if let Some(room) = self.room_of_remote(&remote) {
                        self.inbox.chat_state_from_network(&room, &NetChatState { muted_until: Some(until_ms), ..Default::default() }, true);
                    }
                }
                StateChange::Pinned { remote, on } => {
                    if let Some(room) = self.room_of_remote(&remote) {
                        self.inbox.chat_state_from_network(&room, &NetChatState { pinned: Some(on), ..Default::default() }, true);
                    }
                }
                StateChange::PinnedOnly(order) => {
                    // Every chat of this account that Telegram had pinned and no longer does.
                    let login = self.me().unwrap_or_default();
                    let rooms: Vec<(String, String)> = self
                        .inbox
                        .db()
                        .prepare("SELECT room_id, portal_id FROM room WHERE network=?1 AND login_id=?2")
                        .and_then(|mut q| q.query_map(rusqlite::params![super::NET, login], |r| Ok((r.get(0)?, r.get(1)?))).map(|r| r.flatten().collect()))
                        .unwrap_or_default();
                    for (room, portal) in rooms {
                        let on = order.contains(&portal);
                        let was = self.inbox.setting(&format!("netstate.pin.{room}")).as_deref() == Some("1");
                        if on || was {
                            self.inbox.chat_state_from_network(&room, &NetChatState { pinned: Some(on), ..Default::default() }, true);
                        }
                    }
                }
                StateChange::Archived { remote, on } => {
                    if let Some(room) = self.room_of_remote(&remote) {
                        self.inbox.chat_state_from_network(&room, &NetChatState { archived: Some(on), ..Default::default() }, true);
                    }
                }
            }
        }
    }

    /// Mutes (`until_ms`: 0 not muted, -1 for good, else its end) a chat in Telegram too.
    pub async fn push_mute(&self, remote: &str, until_ms: i64) {
        if remote.contains('/') {
            return;
        }
        let (Ok(client), Ok(peer)) = (self.client(), self.peer(remote).await) else { return };
        let req = tl::functions::account::UpdateNotifySettings {
            peer: tl::enums::InputNotifyPeer::Peer(tl::types::InputNotifyPeer { peer: (&peer).into() }),
            settings: tl::enums::InputPeerNotifySettings::Settings(tl::types::InputPeerNotifySettings {
                show_previews: None,
                silent: None,
                mute_until: Some(mute_until(until_ms)),
                sound: None,
                stories_muted: None,
                stories_hide_sender: None,
                stories_sound: None,
            }),
        };
        if let Err(e) = client.invoke(&req).await {
            log::info!("telegram mute: {e}");
        }
    }

    /// Pins or unpins a chat in Telegram's main list too.
    pub async fn push_pin(&self, remote: &str, on: bool) {
        if remote.contains('/') {
            return;
        }
        let (Ok(client), Ok(peer)) = (self.client(), self.peer(remote).await) else { return };
        let req = tl::functions::messages::ToggleDialogPin {
            pinned: on,
            peer: tl::enums::InputDialogPeer::Peer(tl::types::InputDialogPeer { peer: (&peer).into() }),
        };
        // PINNED_DIALOGS_TOO_MUCH: Telegram's own limit (5 without Premium); pinned here only.
        if let Err(e) = client.invoke(&req).await {
            log::info!("telegram pin: {e}");
        }
    }

    /// Moves a chat to Telegram's archive (folder 1), or back to the main list.
    pub async fn push_archive(&self, remote: &str, on: bool) {
        if remote.contains('/') {
            return;
        }
        let (Ok(client), Ok(peer)) = (self.client(), self.peer(remote).await) else { return };
        let req = tl::functions::folders::EditPeerFolders {
            folder_peers: vec![tl::enums::InputFolderPeer::Peer(tl::types::InputFolderPeer { peer: (&peer).into(), folder_id: if on { 1 } else { 0 } })],
        };
        if let Err(e) = client.invoke(&req).await {
            log::info!("telegram archive: {e}");
        }
    }

    /// The archived chats (folder 1), up to 300: each one's chat here (created when missing,
    /// with its last message) marked archived, pinned and muted as Telegram has it.
    pub(super) async fn load_archive(&self, client: &grammers_client::Client) {
        let mut req = tl::functions::messages::GetDialogs {
            exclude_pinned: false,
            folder_id: Some(1),
            offset_date: 0,
            offset_id: 0,
            offset_peer: tl::enums::InputPeer::Empty,
            limit: 100,
            hash: 0,
        };
        let mut seen = 0;
        let mut fetched = 0;
        for _ in 0..3 {
            let (dialogs, messages, users, chats, last) = match client.invoke(&req).await {
                Ok(tl::enums::messages::Dialogs::Dialogs(d)) => (d.dialogs, d.messages, d.users, d.chats, true),
                Ok(tl::enums::messages::Dialogs::Slice(d)) => {
                    let last = d.dialogs.len() < 100;
                    (d.dialogs, d.messages, d.users, d.chats, last)
                }
                Ok(tl::enums::messages::Dialogs::NotModified(_)) => return,
                Err(e) => {
                    log::info!("telegram archive list: {e}");
                    return;
                }
            };
            let peers: Vec<Peer> = users
                .into_iter()
                .map(|u| Peer::User(User::from_raw(client, u)))
                .chain(chats.into_iter().map(|c| Peer::from_raw(client, c)))
                .collect();
            let mut tops: Vec<(String, i32, PeerId)> = vec![];
            for d in &dialogs {
                let tl::enums::Dialog::Dialog(d) = d else { continue };
                let id = PeerId::from(d.peer.clone());
                let Some(peer) = peers.iter().find(|p| p.id() == id) else { continue };
                let room = self.room(peer);
                self.inbox.chat_state_from_network(&room, &dialog_state(d), false);
                if self.inbox.db().query_row("SELECT last_ts FROM room WHERE room_id=?", [&room], |r| r.get::<_, i64>(0)).unwrap_or(0) == 0 {
                    tops.push((room, d.top_message, id));
                }
                seen += 1;
            }
            // Chats new here: their last message (one request each, 30 at most per sync; the
            // others show it once something new comes or the chat is opened).
            for (room, top, id) in tops {
                if fetched >= 30 {
                    break;
                }
                fetched += 1;
                let Some(r) = id_ref(&peers, id).await else { continue };
                if let Ok(mut got) = client.get_messages_by_id(r, &[top]).await
                    && let Some(Some(m)) = got.pop()
                {
                    self.store(&room, &m, false);
                }
                tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            }
            if last || seen >= 300 {
                break;
            }
            // The next page starts after the last dialog's top message.
            let Some(tl::enums::Dialog::Dialog(d)) = dialogs.last() else { break };
            // Message IDs are per channel: the same number can be another chat's message.
            let Some(last_msg) = messages.iter().find(|m| message_id(m) == d.top_message && message_peer(m).as_ref() == Some(&d.peer)) else { break };
            req.offset_id = d.top_message;
            req.offset_date = message_date(last_msg);
            match id_ref(&peers, PeerId::from(d.peer.clone())).await {
                Some(r) => req.offset_peer = r.into(),
                None => break,
            }
        }
    }
}

fn message_id(m: &tl::enums::Message) -> i32 {
    match m {
        tl::enums::Message::Message(m) => m.id,
        tl::enums::Message::Service(m) => m.id,
        tl::enums::Message::Empty(m) => m.id,
    }
}

/// The chat a message is in.
fn message_peer(m: &tl::enums::Message) -> Option<tl::enums::Peer> {
    match m {
        tl::enums::Message::Message(m) => Some(m.peer_id.clone()),
        tl::enums::Message::Service(m) => Some(m.peer_id.clone()),
        tl::enums::Message::Empty(m) => m.peer_id.clone(),
    }
}

fn message_date(m: &tl::enums::Message) -> i32 {
    match m {
        tl::enums::Message::Message(m) => m.date,
        tl::enums::Message::Service(m) => m.date,
        tl::enums::Message::Empty(_) => 0,
    }
}

async fn id_ref(peers: &[Peer], id: PeerId) -> Option<grammers_client::session::types::PeerRef> {
    let p = peers.iter().find(|p| p.id() == id)?;
    p.to_ref().await.ok().flatten()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tl::enums::{Peer as P, Update as U};

    fn user(id: i64) -> P {
        P::User(tl::types::PeerUser { user_id: id })
    }

    #[test]
    fn mutes_both_ways() {
        assert_eq!(mute_ms(None), 0);
        assert_eq!(mute_ms(Some(0)), 0);
        assert_eq!(mute_ms(Some(i32::MAX)), -1);
        let in_an_hour = (crate::inbox::now_ms() / 1000 + 3600) as i32;
        assert_eq!(mute_ms(Some(in_an_hour)), in_an_hour as i64 * 1000);
        assert_eq!(mute_until(0), 0);
        assert_eq!(mute_until(-1), i32::MAX);
        assert_eq!(mute_until(in_an_hour as i64 * 1000), in_an_hour);
    }

    #[test]
    fn reads_state_updates() {
        let u = U::NotifySettings(tl::types::UpdateNotifySettings {
            peer: tl::enums::NotifyPeer::Peer(tl::types::NotifyPeer { peer: user(7) }),
            notify_settings: tl::enums::PeerNotifySettings::Settings(tl::types::PeerNotifySettings {
                show_previews: None,
                silent: None,
                mute_until: Some(i32::MAX),
                ios_sound: None,
                android_sound: None,
                other_sound: None,
                stories_muted: None,
                stories_hide_sender: None,
                stories_ios_sound: None,
                stories_android_sound: None,
                stories_other_sound: None,
            }),
        });
        assert_eq!(state_change(&u), Some(vec![StateChange::Muted { remote: "7".into(), until_ms: -1 }]));
        let u = U::DialogPinned(tl::types::UpdateDialogPinned {
            pinned: true,
            folder_id: None,
            peer: tl::enums::DialogPeer::Peer(tl::types::DialogPeer { peer: user(7) }),
        });
        assert_eq!(state_change(&u), Some(vec![StateChange::Pinned { remote: "7".into(), on: true }]));
        // A pin inside the archive is not a pin of the main list.
        let u = U::DialogPinned(tl::types::UpdateDialogPinned {
            pinned: true,
            folder_id: Some(1),
            peer: tl::enums::DialogPeer::Peer(tl::types::DialogPeer { peer: user(7) }),
        });
        assert_eq!(state_change(&u), None);
        let u = U::FolderPeers(tl::types::UpdateFolderPeers {
            folder_peers: vec![
                tl::enums::FolderPeer::Peer(tl::types::FolderPeer { peer: user(7), folder_id: 1 }),
                tl::enums::FolderPeer::Peer(tl::types::FolderPeer { peer: P::Chat(tl::types::PeerChat { chat_id: 9 }), folder_id: 0 }),
            ],
            pts: 1,
            pts_count: 1,
        });
        assert_eq!(
            state_change(&u),
            Some(vec![StateChange::Archived { remote: "7".into(), on: true }, StateChange::Archived { remote: "-9".into(), on: false }])
        );
        let u = U::PinnedDialogs(tl::types::UpdatePinnedDialogs {
            folder_id: None,
            order: Some(vec![tl::enums::DialogPeer::Peer(tl::types::DialogPeer { peer: user(7) })]),
        });
        assert_eq!(state_change(&u), Some(vec![StateChange::PinnedOnly(vec!["7".into()])]));
    }
}
