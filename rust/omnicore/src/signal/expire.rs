//! Disappearing messages, as Signal's apps keep them: each message carries its chat's timer
//! (seconds). A message from someone else starts its timer once it is read (here, or on the
//! phone, which tells its linked devices); one the user sent starts it when sent. When the time
//! is up the message goes, here as on the phone. A change of the timer shows in the chat.

use std::time::Duration;

use serde_json::{Value, json};

use super::content::{self, Data};
use super::send::now;
use super::{NET, Signal};
use crate::inbox::NewMessage;

/// How often the messages whose time is up are looked for, at most.
const SWEEP_EVERY: Duration = Duration::from_secs(5);

/// What a chat shows when its timer changes (said in the app's language: see I18n*.kt).
pub fn timer_notice(secs: u32) -> &'static str {
    match secs {
        0 => "Disappearing messages turned off",
        30 => "Disappearing messages set to 30 seconds",
        300 => "Disappearing messages set to 5 minutes",
        3600 => "Disappearing messages set to 1 hour",
        28_800 => "Disappearing messages set to 8 hours",
        86_400 => "Disappearing messages set to 1 day",
        604_800 => "Disappearing messages set to 1 week",
        2_419_200 => "Disappearing messages set to 4 weeks",
        7_776_000 => "Disappearing messages set to 90 days",
        _ => "Disappearing messages timer changed",
    }
}

pub fn notice_content(secs: u32) -> Value {
    json!({ "msgtype": "m.notice", "body": timer_notice(secs), "com.omnichat.unsupported": true, "com.omnichat.timer": secs })
}

impl Signal {
    /// A message of a chat with a timer: kept to go when its time is up.
    pub(super) fn note_expiring(&self, room: &str, remote: &str, secs: u32, mine: bool, ts: u64, started: u64) {
        if secs == 0 {
            return;
        }
        self.store.put_expiring(room, remote, secs, mine, ts as i64, started as i64);
    }

    /// A chat read up to a time (here or on the phone): the timers of its messages start.
    pub(super) fn read_until(&self, room: &str, upto: i64) {
        self.store.start_expiring(room, upto, now() as i64);
    }

    /// The messages whose time is up, gone. One that couldn't be removed keeps its timer, and
    /// is tried again on the next sweep.
    pub(super) fn sweep_expired(&self) {
        for (room, remote) in self.store.due_expiring(now() as i64) {
            if self.remove_message(&room, &remote) {
                self.store.remove_expiring(&room, &remote);
            }
        }
    }

    /// Looks for messages whose time is up as long as the account is linked: connected or not
    /// (a paused network still shows its chats here, so their messages must still go). One loop
    /// per account, whatever the reconnections.
    pub(super) fn run_expiry(&self) {
        let Ok(rt) = tokio::runtime::Handle::try_current() else { return };
        {
            let mut s = self.lock();
            if s.expiring {
                return;
            }
            s.expiring = true;
        }
        let me = self.clone();
        rt.spawn(async move {
            loop {
                {
                    let mut s = me.lock();
                    if !me.paired() {
                        s.expiring = false;
                        return;
                    }
                }
                me.sweep_expired();
                let wait = me
                    .store
                    .next_expiry()
                    .map(|t| Duration::from_millis((t - now() as i64).clamp(200, SWEEP_EVERY.as_millis() as i64) as u64))
                    .unwrap_or(SWEEP_EVERY);
                tokio::time::sleep(wait).await;
            }
        });
    }

    /// Disappearing messages kept going while the network is paused (no connection).
    pub fn keep_expiring(&self, rt: &tokio::runtime::Handle) {
        let _rt = rt.enter();
        self.run_expiry();
    }

    /// The timer of a chat changed by a message: shown in it as Signal's apps do.
    pub(super) fn timer_changed(&self, room: &str, sender: &str, mine: bool, ts: u64, secs: u32) {
        let id = super::recv::msg_id(sender, ts);
        let remote_sender = if mine { String::new() } else { sender.to_string() };
        self.inbox.add_message(NET, NewMessage { room, remote_id: &id, remote_sender: &remote_sender, mine, ts: ts as i64, content: notice_content(secs), status: "sent", live: false });
        self.inbox.emit("room", room, "", NET, None);
    }

    /// Sets a one-to-one chat's timer (seconds, 0: off), for both people and the phone.
    pub async fn set_timer(&self, portal: &str, secs: u32) -> super::crypto::Res<()> {
        let peer = Self::person(portal)?;
        let (_, version) = self.chat_timer(&peer);
        let version = version.max(1) + 1;
        let ts = now();
        let mut d = Vec::new();
        crate::tt::pb::num(&mut d, 4, u64::from(content::FLAG_EXPIRATION_UPDATE));
        let pk = self.profile_key();
        if !pk.is_empty() {
            crate::tt::pb::bytes(&mut d, 6, &pk);
        }
        crate::tt::pb::num(&mut d, 7, ts);
        content::add_timer(&mut d, (secs, version));
        self.send_data(&peer, &d, ts).await?;
        self.note_timer(&peer, &Data { expire_timer: secs, expire_timer_version: version, ..Default::default() });
        if let Some(room) = self.room_of_portal(&peer) {
            let me = self.me().unwrap_or_default();
            self.timer_changed(&room, &me, true, ts, secs);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::signal::store::Store;

    #[test]
    fn notices_and_timers() {
        assert_eq!(timer_notice(0), "Disappearing messages turned off");
        assert_eq!(timer_notice(604_800), "Disappearing messages set to 1 week");
        assert_eq!(timer_notice(17), "Disappearing messages timer changed");
        let s = Store::memory();
        // Theirs, read later; ours, started when sent.
        s.put_expiring("!r", "a:1", 10, false, 1_000, 0);
        s.put_expiring("!r", "me:2", 10, true, 2_000, 2_000);
        assert_eq!(s.due_expiring(50_000), vec![("!r".to_string(), "me:2".to_string())]);
        assert_eq!(s.start_expiring("!r", 1_500, 30_000), 1);
        assert_eq!(s.expiring("!r", "a:1"), Some((10, 30_000)));
        assert!(s.due_expiring(39_999).iter().all(|(_, r)| r != "a:1"));
        assert!(s.due_expiring(40_000).iter().any(|(_, r)| r == "a:1"));
        assert_eq!(s.next_expiry(), Some(12_000));
        s.remove_expiring("!r", "me:2");
        assert_eq!(s.next_expiry(), Some(40_000));
        // A start already known isn't moved back.
        s.put_expiring("!r", "a:1", 10, false, 1_000, 0);
        assert_eq!(s.expiring("!r", "a:1"), Some((10, 30_000)));
    }
}
