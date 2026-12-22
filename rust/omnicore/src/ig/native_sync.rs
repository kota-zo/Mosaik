//! An account logged in as the Android app (every login typed in Mosaik) runs on the app's own API
//! (native/direct.rs), not on instagram.com: the website sends the app's session to
//! /challenge/. Its mode is kept with the account (`ig.mode` = "native"); connecting reads the
//! DM inbox over i.instagram.com, then again every 30 s or so (only now and then while the
//! app's realtime, native/realtime.rs, brings the changes). No web page, socket or call
//! signalling is opened for it, and what only the web client does yet is refused with
//! [NATIVE_ONLY] (`Ig::session` is the web's one door).
//!
//! Chats are stored as the web client stores them (`key|long` portal ids), with the app's ids:
//! people are their Instagram pk (the web's are their messaging fbid), messages their item id
//! (digits only; the web's start `mid.`). Reactions, edits and unsent items are read from the
//! same pages, with the web client's rules (`Ig::add_nodes`). What the web
//! client stored before such a login takes the app's ids (ig/web_to_app.rs).

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};

use super::native::Native;
use super::native::direct::{NInbox, NItem, NThread};
use super::native::polls;
use super::native::visual::{self, ViewMode};
use super::{DOWN_POLL_MS, Ig, LIVE_POLL_MS, NET, POLL, R, best_candidate, err, stable_pic};
use crate::engine::EngineError;
use crate::inbox::{Inbox, NewMessage, now_ms};

/// What a web-only action says for an account logged in as the app.
pub(crate) const NATIVE_ONLY: &str = "Not available yet for Instagram in Mosaik";

/// The account's mode setting's value for an account logged in as the app.
const MODE_NATIVE: &str = "native";

/// Threads read per inbox page, as the app's first page.
const INBOX_PAGE: u32 = 20;

/// Items read when a thread is read again or scrolled up.
const THREAD_PAGE: u32 = 20;

/// The inbox's older pages: read once a day at most, up to this many past the first (20 chats
/// each), a pause of about this long before each (a burst of reads is what Instagram limits).
const OLDER_INBOX_PAGES: usize = 30;
const OLDER_INBOX_PAUSE: Duration = Duration::from_millis(1500);
const DAY_MS: i64 = 86_400_000;

/// How a disappearing photo or video is stored: the app may leave one out of a page once it
/// is seen, which is not an unsend.
const DISAPPEARING: &str = "📷 Disappearing photo or video";

/// How often a photo or video may still be watched here, the engine's rule for every network
/// (engine_wa.rs `view_once_open`): "viewed" once, "replayed" twice, "opened" no more, "sent"
/// the user's own.
const VIEW_ONCE: &str = "com.omnichat.view_once";
/// A first watch on another device leaves only the replay for this account.
const REPLAY_LEFT: &str = "com.omnichat.ig_replay_left";

/// What the API says when the session itself is refused: logged out, or a check of the
/// account (`authed_send` puts the HTTP status in its errors). Asking again would only repeat
/// it; the user clears it in Instagram and logs in again.
fn is_auth_failure(e: &str) -> bool {
    let e = e.to_ascii_lowercase();
    ["login_required", "challenge_required", "checkpoint_required", "http 401", "http 403", "no native session"].iter().any(|k| e.contains(k))
}

/// A thread to read again after an inbox read: (room, thread id, its activity key, activity).
type Reread = (String, String, String, i64);

/// Pages read at most, at once, to reach the messages a chat already had (200 messages).
const GAP_PAGES: usize = 10;
const GAP_PAUSE: Duration = Duration::from_millis(375);

/// Set per chat while messages may be missing between those it had (their latest time, the
/// value) and the newer ones: until they are read, whatever fails or stops meanwhile.
const GAP: &str = "ig.native_gap.";

impl Ig {
    /// Whether the account logged in as the Android app (and runs on its API).
    pub(crate) fn native_mode(&self) -> bool {
        self.inbox.setting(&self.skey("mode")).as_deref() == Some(MODE_NATIVE)
    }

    /// Sets the account's mode: on after a native login, off for a web one.
    pub(crate) fn set_native_mode(&self, on: bool) {
        self.inbox.set_setting(&self.skey("mode"), if on { MODE_NATIVE } else { "" });
    }

    /// Refuses a web call for an account logged in as the app.
    pub(crate) fn web_only(&self) -> R<()> {
        if self.native_mode() { Err(err(NATIVE_ONLY)) } else { Ok(()) }
    }

    pub(crate) fn native(&self) -> Option<Arc<Native>> {
        self.lock().native.clone()
    }

    /// The app's session, for the private API calls the web's /api/v1 would make: the account
    /// runs as the app and has no web session.
    pub(crate) fn native_api(&self) -> Option<Arc<Native>> {
        if !self.native_mode() || self.lock().session.is_some() {
            return None;
        }
        self.native()
    }

    /// One page of the Reels tab as the app shows it (`clips/connected/`, aiograpi's
    /// `reels_timeline_media`, MIT), in the website's shape (`edges` of `node`s, `page_info`)
    /// so the feed reads it as before. `max_id` empty for the first page.
    pub(crate) async fn native_reels(&self, max_id: &str) -> R<Value> {
        let n = self.native().ok_or_else(|| err("Instagram is not connected"))?;
        let v = n.clips_page(max_id).await?;
        let items = v.get("items").or_else(|| v.get("items_with_ads")).and_then(Value::as_array).cloned().unwrap_or_default();
        let edges: Vec<Value> = items.into_iter().filter_map(|i| i.get("media").cloned()).map(|m| json!({ "node": m })).collect();
        let next = v.pointer("/paging_info/max_id").and_then(|x| x.as_str().map(String::from).or_else(|| x.as_i64().map(|n| n.to_string()))).unwrap_or_default();
        let more = v.pointer("/paging_info/more_available").and_then(Value::as_bool).unwrap_or(false);
        Ok(json!({ "edges": edges, "page_info": { "end_cursor": next, "has_next_page": more } }))
    }

    /// Where a chat's cursor to its older messages is kept (the web's and the app's differ).
    pub(super) fn older_key(&self, room: &str) -> String {
        if self.native_mode() { format!("ig.native_older.{room}") } else { format!("ig.older.{room}") }
    }

    /// The app's thread id of a chat (the portal's part after `|`).
    fn native_thread_of(&self, room: &str) -> Option<String> {
        let portal: String = self.inbox.db().query_row("SELECT portal_id FROM room WHERE room_id=?", [room], |r| r.get(0)).ok()?;
        Some(Self::thread_long(&portal).to_string()).filter(|t| !t.is_empty())
    }

    /// Connects with the saved native session: one inbox read checks it and fills the chats,
    /// then the reads go on in the background.
    pub(super) async fn connect_native(&self) -> R<()> {
        let n = Native::new(self.inbox.clone(), self.slot)?;
        let Some(session) = n.saved_session() else {
            return Err(err("not logged in to Instagram"));
        };
        self.lock().stopped = false;
        let page = match n.inbox(None, INBOX_PAGE).await {
            Ok(p) => p,
            Err(e) => {
                if is_auth_failure(&e.to_string()) {
                    self.native_refused(&e.to_string());
                } else {
                    self.lock().error = e.to_string();
                    self.changed();
                    self.connect_later();
                }
                return Err(e);
            }
        };
        self.inbox.set_setting(&self.skey("user_id"), &session.user_id);
        self.keep_iris_seq(&page);
        if let Some(v) = page.viewer.as_ref().filter(|v| v.pk == session.user_id && !v.username.is_empty())
            && self.my_name().is_empty()
        {
            self.inbox.set_setting(&self.skey("username"), &v.username);
        }
        let n = Arc::new(n);
        let start = {
            let mut i = self.lock();
            i.native = Some(n.clone());
            i.error.clear();
            i.retry_fails = 0;
            let start = !i.running;
            i.running = true;
            start
        };
        self.changed();
        let live = self.lock().synced;
        let rereads = self.store_native_inbox(&page, live);
        let first = page.next_cursor.clone();
        let me = self.clone();
        tokio::spawn(async move {
            me.read_again(&n, rereads, live).await;
            me.lock().synced = true;
            if start {
                let older = me.clone();
                tokio::spawn(async move {
                    let reader = older.clone();
                    let fetch = move |cursor: String| {
                        let reader = reader.clone();
                        async move {
                            let n = reader.native().ok_or_else(|| err("Instagram is not connected"))?;
                            n.inbox(Some(&cursor), INBOX_PAGE).await
                        }
                    };
                    older.native_older_inbox(first, OLDER_INBOX_PAUSE, fetch).await;
                });
                // Messages, receipts and typing as they happen (native/realtime.rs), for as long
                // as the inbox reads go on.
                let rt = me.clone();
                let realtime = tokio::spawn(async move { rt.native_realtime().await });
                // Calls ring on the app's signalling stream (ig/native/calls.rs).
                me.start_call_signaling();
                me.native_loop().await;
                realtime.abort();
                me.lock().live = false;
            }
        });
        Ok(())
    }

    /// The inbox read every 30 s or so (at once on a new network), until the account is
    /// disconnected or its session refused; only now and then while the realtime brings the
    /// changes (`live`). Failed reads wait longer each time, up to 5 min.
    async fn native_loop(&self) {
        let mut net = self.net_watch();
        let mut backoff = crate::client_id::Backoff::new(Duration::from_millis(DOWN_POLL_MS as u64), Duration::from_secs(300));
        let mut polled = now_ms();
        loop {
            let moved = crate::client_id::wait_or_network(&mut net, crate::client_id::jitter(POLL, 0.2)).await;
            let Some(n) = self.native() else { break };
            if moved {
                backoff.ok();
                polled = 0;
            }
            let pace = if self.lock().live { LIVE_POLL_MS } else { DOWN_POLL_MS };
            if now_ms() - polled < crate::client_id::jitter(Duration::from_millis(pace as u64), 0.2).as_millis() as i64 {
                continue;
            }
            polled = now_ms();
            match self.native_poll(&n).await {
                Ok(()) => backoff.ok(),
                Err(e) if is_auth_failure(&e.to_string()) => {
                    self.native_refused(&e.to_string());
                    break;
                }
                Err(e) => {
                    log::warn!("instagram (app) poll: {e}");
                    if crate::client_id::wait_or_network(&mut net, backoff.fail_for(&e.to_string())).await {
                        backoff.ok();
                    }
                }
            }
        }
        self.lock().running = false;
    }

    pub(super) async fn native_poll(&self, n: &Native) -> R<()> {
        let page = n.inbox(None, INBOX_PAGE).await?;
        self.keep_iris_seq(&page);
        let live = self.lock().synced;
        let rereads = self.store_native_inbox(&page, live);
        self.read_again(n, rereads, live).await;
        Ok(())
    }

    /// Instagram refused the session (logged out, or the account to be checked): everything
    /// stops and the account asks to log in again, as the web client does after a check.
    fn native_refused(&self, why: &str) {
        log::warn!("instagram (app): session refused ({why}): stopped until logged in again");
        {
            let mut i = self.lock();
            i.native = None;
            i.native_rt = None;
            i.stopped = true;
            i.error = "Instagram wants to check the account: open Instagram, then log in again".into();
        }
        self.inbox.set_setting(&self.skey("native.token"), "");
        self.changed();
    }

    /// Stores an inbox page: every chat with the items the page carries, its receipts, mute,
    /// pin and unread mark. Returns the chats to read again: those whose new items may not all
    /// be in the page. A chat seen for the first time is not read again (a first sync would
    /// read every chat).
    pub(super) fn store_native_inbox(&self, page: &NInbox, live: bool) -> Vec<Reread> {
        let mut rereads = Vec::new();
        for t in &page.threads {
            let Some(room) = self.upsert_native_thread(t) else { continue };
            let act_key = format!("ig.act.{room}");
            let known = self.inbox.setting(&act_key);
            let activity = t.last_activity_ms.to_string();
            let moved = known.as_deref().is_some_and(|k| k != activity);
            let newest_unknown = t.items.first().is_some_and(|i| self.inbox.event_of(&room, &i.item_id).is_none());
            // The page holds everything new when one of its items was here already, or when the
            // thread has nothing older than them.
            let covered = !t.has_older || t.items.iter().any(|i| self.inbox.event_of(&room, &i.item_id).is_some());
            let missing = known.is_some() && (moved || newest_unknown) && !covered;
            let gap = self.native_gap(&room);
            if missing && gap.is_none() {
                self.note_native_gap(&room);
            }
            self.add_native_items(&room, &t.items, live, true);
            self.keep_native_older(&room, t, false);
            // A gap left by a read that failed or was cut short: again too, though the page's
            // items are here now.
            if missing || gap.is_some() {
                rereads.push((room.clone(), t.thread_id.clone(), act_key, t.last_activity_ms));
            } else if known.as_deref() != Some(activity.as_str()) {
                self.inbox.set_setting(&act_key, &activity);
            }
            self.native_receipts(&room, t);
            // "Mark as unread", muted and pinned in the app (applied when they change there).
            self.inbox.unread_mark_from_list(&room, t.marked_unread);
            self.apply_list_state(&room, &json!({ "is_muted": t.muted, "is_pinned": t.pinned }));
        }
        rereads
    }

    /// Reads chats again, two at a time after short random pauses, as the web client does (a
    /// burst of reads is what Instagram limits).
    async fn read_again(&self, n: &Native, rereads: Vec<Reread>, live: bool) {
        use futures_util::StreamExt;
        futures_util::stream::iter(rereads)
            .map(|(room, thread_id, act_key, activity)| async move {
                let id = &thread_id;
                match self.native_catch_up(&room, live, GAP_PAUSE, |c| async move { n.thread(id, c.as_deref(), THREAD_PAGE).await }).await {
                    Ok(()) => self.inbox.set_setting(&act_key, &activity.to_string()),
                    Err(e) => log::warn!("instagram (app) thread {room}: {e}"),
                }
            })
            .buffer_unordered(2)
            .collect::<Vec<()>>()
            .await;
    }

    /// The time of the last message a chat had before a gap in it, when it has one.
    fn native_gap(&self, room: &str) -> Option<i64> {
        self.inbox.setting(&format!("{GAP}{room}")).and_then(|v| v.parse().ok()).filter(|t| *t > 0)
    }

    /// Notes that messages may be missing after the last one here (called before the newer ones
    /// are stored). A chat with no message has nothing to be joined to.
    fn note_native_gap(&self, room: &str) {
        let last: i64 = self
            .inbox
            .db()
            .query_row(
                "SELECT coalesce(max(e.ts), 0) FROM event e JOIN rs_message m ON m.event_id=e.event_id
                  WHERE e.room_id=? AND e.state_key IS NULL AND m.remote_id NOT LIKE 'pending-%'",
                [room],
                |r| r.get(0),
            )
            .unwrap_or(0);
        if last > 0 {
            self.inbox.set_setting(&format!("{GAP}{room}"), &last.to_string());
        }
    }

    /// Reads a chat's latest items, then the pages before them down to the messages it had when
    /// there is a gap ([GAP]): a page is 20 items, and more may have come meanwhile. Past
    /// [GAP_PAGES], scrolling up goes on from there (known items are gone through again rather
    /// than the missing ones never read). An error leaves the gap noted, for the next read.
    async fn native_catch_up<F, Fut>(&self, room: &str, live: bool, pause: Duration, mut page: F) -> R<()>
    where
        F: FnMut(Option<String>) -> Fut,
        Fut: Future<Output = R<NThread>>,
    {
        let gap = self.native_gap(room);
        let mut cursor: Option<String> = None;
        for n in 0..GAP_PAGES {
            tokio::time::sleep(crate::client_id::jitter(pause, 1.0 / 3.0)).await;
            let t = page(cursor.take()).await?;
            if n == 0 {
                self.store_native_thread(&t, live);
            } else {
                // As history: older than what was just announced.
                self.add_native_items(room, &t.items, false, false);
            }
            let Some(gap) = gap else { return Ok(()) };
            let oldest = t.items.iter().map(|i| i.ts_ms).filter(|ts| *ts > 0).min();
            if !t.has_older || t.oldest_cursor.is_empty() || oldest.is_some_and(|o| o <= gap) {
                break;
            }
            if n + 1 == GAP_PAGES {
                log::info!("instagram (app): a chat had more than {GAP_PAGES} pages to catch up, the rest when scrolled up");
                self.keep_native_older(room, &t, true);
            }
            cursor = Some(t.oldest_cursor);
        }
        self.inbox.set_setting(&format!("{GAP}{room}"), "");
        Ok(())
    }

    /// Stores a thread read on its own (its latest items). Returns its room.
    pub(super) fn store_native_thread(&self, t: &NThread, live: bool) -> Option<String> {
        let room = self.upsert_native_thread(t)?;
        self.add_native_items(&room, &t.items, live, true);
        self.keep_native_older(&room, t, false);
        self.native_receipts(&room, t);
        Some(room)
    }

    /// The room of a thread (created on first sight), with its name, photo and people.
    fn upsert_native_thread(&self, t: &NThread) -> Option<String> {
        let key = if t.thread_v2_id.is_empty() { t.thread_id.as_str() } else { t.thread_v2_id.as_str() };
        if key.is_empty() {
            return None;
        }
        let first = t.users.first();
        let name = if !t.title.is_empty() {
            t.title.clone()
        } else {
            first.map(|u| if u.full_name.is_empty() { u.username.clone() } else { u.full_name.clone() }).unwrap_or_default()
        };
        let login = self.me().unwrap_or_default();
        self.adopt(&login, key, &t.thread_id);
        let (room, _) = self.inbox.room_for(NET, &login, &format!("{key}|{}", t.thread_id), !t.is_group, &name);
        if !t.is_group
            && let Some(pic) = first.map(|u| u.pic.as_str()).filter(|p| !p.is_empty())
        {
            let old: String = self.inbox.db().query_row("SELECT avatar FROM room WHERE room_id=?", [&room], |r| r.get(0)).unwrap_or_default();
            self.inbox.set_room_field(&room, "avatar", stable_pic(&old, pic));
        }
        for u in &t.users {
            let uid = Inbox::user_id(NET, &u.pk);
            let uname = if u.full_name.is_empty() { u.username.as_str() } else { u.full_name.as_str() };
            let old: String = self.inbox.db().query_row("SELECT avatar FROM profile WHERE user_id=?", [&uid], |r| r.get(0)).unwrap_or_default();
            let pic = stable_pic(&old, &u.pic);
            self.inbox.set_profile(&uid, uname, pic);
            self.inbox.set_member(&room, &uid, uname, pic);
            // The Instagram ID and username, for profiles and new chats.
            let _ = self.inbox.db().execute(
                "UPDATE profile SET extra=json_set(extra, '$.igid', ?, '$.username', ?) WHERE user_id=?",
                rusqlite::params![u.pk, u.username, uid],
            );
            // Their Facebook id: a call names its caller by it (ig_call.rs).
            if !u.fbid.is_empty() {
                let _ = self.inbox.db().execute("UPDATE profile SET extra=json_set(extra, '$.fbid', ?) WHERE user_id=?", rusqlite::params![u.fbid, uid]);
            }
        }
        // A chat the web client read before: its people take their app id, its messages kept
        // once (ig/web_to_app.rs).
        self.web_to_app(&room, t);
        Some(room)
    }

    /// Items of a thread (newest first, as the API gives them), stored oldest first so a reply
    /// finds the item it answers, with their reactions as they are now; one edited since is
    /// updated, and one here but no longer in the page's span was unsent (`newest`: the page is
    /// the thread's latest one). Returns how many were added.
    fn add_native_items(&self, room: &str, items: &[NItem], live: bool, newest: bool) -> usize {
        let me = self.me().unwrap_or_default();
        let gone = self.native_unsent(room, items, newest);
        if gone > 0 {
            log::info!("instagram (app): {gone} unsent message(s)");
        }
        let mut added = 0;
        for it in items.iter().rev() {
            // A message the web client stored before takes the item's id (ig/web_to_app.rs).
            if self.inbox.event_of(room, &it.item_id).is_some() || self.adopt_web_copy(room, it, &me) {
                self.native_edited(room, it);
                self.native_poll_changed(room, it, &me);
                self.native_visual_changed(room, it, &me, false);
            } else if self.add_native_item(room, it, &me, live) {
                added += 1;
            }
            self.native_reactions(room, it, &me, live);
        }
        added
    }

    /// One item the realtime brought (native/realtime.rs): added live, or its words updated
    /// when it is here already; its reactions set only when it carries them (a change may come
    /// without). Nothing is taken as unsent from it: it is not a page.
    pub(super) fn native_live_item(&self, room: &str, it: &NItem) {
        let me = self.me().unwrap_or_default();
        if self.inbox.event_of(room, &it.item_id).is_some() || self.adopt_web_copy(room, it, &me) {
            self.native_edited(room, it);
            self.native_poll_changed(room, it, &me);
            // Realtime patches often carry only reactions. A missing asset there
            // says nothing about whether the recipient opened it.
            self.native_visual_changed(room, it, &me, true);
        } else if !self.add_native_item(room, it, &me, true) {
            return;
        }
        if it.raw.get("reactions").is_some() {
            self.native_reactions(room, it, &me, true);
        }
    }

    /// Stores one item not here yet. True when added.
    fn add_native_item(&self, room: &str, it: &NItem, me: &str, live: bool) -> bool {
        if let Some(added) = self.native_poll_item(room, it, me, live) {
            return added;
        }
        let mine = !me.is_empty() && it.user_id == me;
        let Some(mut content) = native_poll(it, me).or_else(|| native_content(it)) else { return false };
        if content.get(crate::polls::IG).is_some() && polls::parse_list_poll(&it.raw).is_some() {
            content[crate::polls::IG]["at"] = json!(it.ts_ms);
        }
        // An older poll first seen here through someone's vote: its card, as quiet as any vote (a
        // new poll's own item has no votes yet).
        let live = live && !polls::parse_list_poll(&it.raw).is_some_and(|p| p.options.iter().any(|o| o.count.unwrap_or(0) > 0 || o.voters.as_ref().is_some_and(|v| !v.is_empty())));
        view_once_for(&mut content, it, me, mine);
        if let Some(ev) = it.reply_to.as_deref().and_then(|r| self.inbox.event_of(room, r)) {
            content["m.relates_to"] = json!({ "m.in_reply_to": { "event_id": ev } });
        }
        let ts = if it.ts_ms > 0 { it.ts_ms } else { now_ms() };
        // Our own message, back before the send's answer: the one shown while sending
        // becomes it.
        let body = content.get("body").and_then(Value::as_str).unwrap_or("").to_string();
        if mine && self.inbox.adopt_pending(room, &it.item_id, &body) {
            return true;
        }
        let m = NewMessage { room, remote_id: &it.item_id, remote_sender: if mine { "" } else { &it.user_id }, mine, ts, content, status: "sent", live };
        self.inbox.add_message(NET, m).is_some()
    }

    /// Messages here within a page's span (its oldest to its newest item) but not in it were
    /// unsent, the web client's rule. The latest page also covers what came after its newest
    /// item (the last message unsent leaves nothing after it), but not the last half minute (a
    /// message just sent may not be in the page yet). Only the app's item ids (digits) are
    /// looked at: messages kept from a web login (`mid.…`) and those still sending
    /// (`pending-…`) are never touched, nor view-once items (the app leaves them out once seen)
    /// and polls (a vote moves them down). Returns how many went.
    fn native_unsent(&self, room: &str, items: &[NItem], newest: bool) -> usize {
        // A page with an item of unknown time has no known span.
        if items.is_empty() || items.iter().any(|i| i.ts_ms <= 0) {
            return 0;
        }
        let from = items.iter().map(|i| i.ts_ms).min().unwrap_or(0);
        let mut to = items.iter().map(|i| i.ts_ms).max().unwrap_or(0);
        if newest {
            to = to.max(now_ms() - 30_000);
        }
        let ids: Vec<&str> = items.iter().map(|i| i.item_id.as_str()).collect();
        let gone: Vec<String> = {
            let db = self.inbox.db();
            let list = serde_json::to_string(&ids).unwrap_or_else(|_| "[]".into());
            let Ok(mut st) = db.prepare(
                "SELECT m.remote_id FROM rs_message m JOIN event e ON e.event_id=m.event_id
                 WHERE m.room_id=?1 AND m.remote_id GLOB '[0-9]*' AND m.remote_id NOT GLOB '*[^0-9]*'
                   AND e.ts>=?2 AND e.ts<=?3 AND e.redacted=0 AND e.state_key IS NULL
                   AND coalesce(json_extract(e.content, '$.body'), '')<>?5
                   AND json_extract(e.content, '$.\"com.omnichat.view_once\"') IS NULL
                   AND json_extract(e.content, '$.\"org.matrix.msc3381.poll.start\"') IS NULL
                   AND m.remote_id NOT IN (SELECT value FROM json_each(?4))",
            ) else {
                return 0;
            };
            st.query_map(rusqlite::params![room, from, to, list, DISAPPEARING], |r| r.get(0)).map(|rows| rows.flatten().collect()).unwrap_or_default()
        };
        for id in &gone {
            self.inbox.redact(room, id);
        }
        gone.len()
    }

    /// A text edited since it came: its new words (the item keeps its id). The API's items
    /// carry no edit mark the references document, so the words are compared, as the web
    /// client does.
    fn native_edited(&self, room: &str, it: &NItem) {
        if !matches!(it.kind.as_str(), "text" | "link") {
            return;
        }
        let Some(new) = it.text.as_deref().filter(|t| !t.is_empty()) else { return };
        let Some(ev) = self.inbox.event_of(room, &it.item_id) else { return };
        let old: String = self.inbox.db().query_row("SELECT content FROM event WHERE event_id=?", [&ev], |r| r.get(0)).unwrap_or_default();
        let old_body = serde_json::from_str::<Value>(&old).ok().and_then(|o| o.get("body").and_then(Value::as_str).map(String::from)).unwrap_or_default();
        // A deleted message's content is empty: it stays deleted.
        if !old_body.is_empty() && old_body != new {
            self.inbox.edit(room, &it.item_id, text(new), now_ms());
        }
    }

    /// An item's reactions set to its list as it is now: those taken back go. An item without
    /// `reactions` has none (the API leaves the field out then). Unchanged ones are not
    /// written again (each write redraws the chat); those read with history never notify.
    fn native_reactions(&self, room: &str, it: &NItem, me: &str, live: bool) {
        let Some(ev) = self.inbox.event_of(room, &it.item_id) else { return };
        let mut senders = Vec::with_capacity(it.reactions.len());
        for r in &it.reactions {
            let mine = !me.is_empty() && r.sender == me;
            let sender = if mine { crate::inbox::ME.to_string() } else { Inbox::user_id(NET, &r.sender) };
            let had: Option<String> =
                self.inbox.db().query_row("SELECT key FROM reaction WHERE target=? AND sender=?", rusqlite::params![ev, sender], |x| x.get(0)).ok();
            if had.as_deref() != Some(r.emoji.as_str()) {
                let ts = if r.ts_ms > 0 { r.ts_ms } else { now_ms() };
                let who = if mine { "" } else { r.sender.as_str() };
                if live {
                    self.inbox.react(NET, room, &it.item_id, who, mine, &r.emoji, ts);
                } else {
                    self.inbox.react_from_history(NET, room, &it.item_id, who, mine, &r.emoji, ts);
                }
            }
            senders.push(sender);
        }
        self.inbox.keep_reactions(room, &it.item_id, &senders);
    }

    /// Who read up to where: the people's receipts, and the user's own read on another device.
    fn native_receipts(&self, room: &str, t: &NThread) {
        let me = self.me().unwrap_or_default();
        if me.is_empty() {
            return;
        }
        for (who, ts) in &t.read_upto {
            if *ts <= 0 {
                continue;
            }
            if *who == me {
                self.inbox.read_elsewhere_upto(room, *ts);
            } else {
                self.inbox.receipt_upto(NET, room, who, *ts);
            }
        }
    }

    /// Keeps where the thread's older items start (`replace`: a page further back was read;
    /// otherwise only the first cursor seen is kept, later reads being the newest page; one
    /// that doesn't say leaves it to a later read).
    fn keep_native_older(&self, room: &str, t: &NThread, replace: bool) {
        let key = format!("ig.native_older.{room}");
        if replace || (t.older_known && self.inbox.setting(&key).is_none()) {
            self.inbox.set_setting(&key, if t.has_older { &t.oldest_cursor } else { "" });
        }
    }

    /// A chat opened here: its latest items, as history.
    pub(super) async fn native_backfill(&self, room: &str) -> R<()> {
        let n = self.native().ok_or_else(|| err("Instagram is not connected"))?;
        let thread = self.native_thread_of(room).ok_or_else(|| err("Instagram: unknown chat"))?;
        let (n, thread) = (&n, &thread);
        self.native_catch_up(room, false, Duration::ZERO, |c| async move { n.thread(thread, c.as_deref(), THREAD_PAGE).await }).await
    }

    /// The page of items before the oldest one here (none left: 0).
    pub(super) async fn native_load_older(&self, room: &str) -> R<usize> {
        let cursor = self.inbox.setting(&format!("ig.native_older.{room}")).unwrap_or_default();
        if cursor.is_empty() {
            return Ok(0);
        }
        let n = self.native().ok_or_else(|| err("Instagram is not connected"))?;
        let thread = self.native_thread_of(room).ok_or_else(|| err("Instagram: unknown chat"))?;
        let t = n.thread(&thread, Some(&cursor), THREAD_PAGE).await?;
        let added = self.add_native_items(room, &t.items, false, false);
        self.keep_native_older(room, &t, true);
        Ok(added)
    }

    /// Sends a text on the app's API (`reply_to`: the replied item's id). Returns the item id.
    pub(super) async fn native_send_text(&self, portal: &str, text: &str, reply_to: Option<&str>) -> R<String> {
        let n = self.native().ok_or_else(|| err("Instagram is not connected"))?;
        n.send_text(Self::thread_long(portal), text, reply_to).await
    }

    /// Sends a photo, a video or a voice message on the app's API; other files are refused
    /// before anything is uploaded.
    pub(super) async fn native_send_media(&self, portal: &str, data: Vec<u8>, mime: &str, voice: bool) -> R<String> {
        let kind = super::native::media::kind_of(mime, voice)?;
        let n = self.native().ok_or_else(|| err("Instagram is not connected"))?;
        n.send_media(Self::thread_long(portal), kind, data, mime).await
    }

    /// Marks the thread seen up to an item on the app's API.
    pub(super) async fn native_mark_read(&self, portal: &str, item_id: &str) {
        let Some(n) = self.native() else { return };
        if let Err(e) = n.mark_seen(Self::thread_long(portal), item_id).await {
            log::warn!("instagram (app) mark read: {e}");
        }
    }

    /// Reacts with `emoji`, or takes back the reaction `old` when `emoji` is empty (the API
    /// names the emoji it removes), on the app's API.
    pub(super) async fn native_react(&self, portal: &str, item_id: &str, emoji: &str, old: &str) -> R<()> {
        let n = self.native().ok_or_else(|| err("Instagram is not connected"))?;
        let on = !emoji.is_empty();
        let which = if on { emoji } else if old.is_empty() { "❤️" } else { old };
        n.react(Self::thread_long(portal), item_id, which, on).await
    }

    /// Edits one of the user's messages on the app's API.
    pub(super) async fn native_edit(&self, portal: &str, item_id: &str, text: &str) -> R<()> {
        let n = self.native().ok_or_else(|| err("Instagram is not connected"))?;
        n.edit_message(Self::thread_long(portal), item_id, text).await
    }

    /// Unsends one of the user's messages on the app's API.
    pub(super) async fn native_unsend(&self, portal: &str, item_id: &str) -> R<()> {
        let n = self.native().ok_or_else(|| err("Instagram is not connected"))?;
        n.unsend(Self::thread_long(portal), item_id).await
    }

    /// The chats past the inbox's first page (`first`: its cursor), as the web client's
    /// `older_threads`: each next page is read after a pause, and its chats added with their
    /// last items, as history. Once a day at most, up to [OLDER_INBOX_PAGES] pages. The run is
    /// kept per account slot (`native.older_inbox`: whose, when it last finished, where it
    /// stopped): one cut short by a disconnection, a failed page or the cap goes on from its page
    /// next time; a page that fails twice in a row starts over.
    pub(super) async fn native_older_inbox<F, Fut>(&self, first: Option<String>, pause: Duration, mut fetch: F)
    where
        F: FnMut(String) -> Fut,
        Fut: Future<Output = R<NInbox>>,
    {
        let key = self.skey("native.older_inbox");
        let user = self.me().unwrap_or_default();
        let state = self.inbox.setting(&key).and_then(|s| serde_json::from_str::<Value>(&s).ok()).filter(|v| v["user"].as_str() == Some(user.as_str()));
        let at = state.as_ref().and_then(|v| v["at"].as_i64()).unwrap_or(0);
        if user.is_empty() || now_ms() - at < DAY_MS {
            return;
        }
        let failed = state.as_ref().and_then(|v| v["failed"].as_str()).unwrap_or("").to_string();
        let keep = |at: i64, cursor: &str, failed: &str| self.inbox.set_setting(&key, &json!({ "user": user, "at": at, "cursor": cursor, "failed": failed }).to_string());
        let save = |at: i64, cursor: &str| keep(at, cursor, "");
        let mut cursor = state.as_ref().and_then(|v| v["cursor"].as_str()).filter(|c| !c.is_empty()).map(str::to_string).or(first);
        let (mut pages, mut chats) = (0, 0);
        while let Some(c) = cursor.take().filter(|c| !c.is_empty()) {
            if pages >= OLDER_INBOX_PAGES {
                // The rest another day, from here.
                log::info!("instagram (app) older chats: {pages} more pages, {chats} chats, more to read");
                save(now_ms(), &c);
                return;
            }
            tokio::time::sleep(crate::client_id::jitter(pause, 1.0 / 3.0)).await;
            if self.native().is_none() {
                return;
            }
            let page = match fetch(c.clone()).await {
                Ok(p) => p,
                Err(e) => {
                    log::warn!("instagram (app) older chats, page {}: {e}", pages + 1);
                    if failed == c { save(at, "") } else { keep(at, &c, &c) }
                    return;
                }
            };
            pages += 1;
            chats += page.threads.len();
            // Chats seen for the first time (no read again) or known ones: nothing is read again
            // from here, the inbox reads do that.
            let _ = self.store_native_inbox(&page, false);
            cursor = page.next_cursor;
            save(at, cursor.as_deref().unwrap_or(""));
        }
        log::info!("instagram (app) older chats: {pages} more pages, {chats} chats");
        save(now_ms(), "");
    }

    /// A poll read again: its votes as they are now. A changed vote (anyone's) brings it back to
    /// the bottom of the chat, as the web client does; a poll kept before its answers were found
    /// becomes the poll. An item of the app's group poll ([polls::parse_list_poll]) updates the
    /// poll's card, whichever item it is (the card itself, or a vote's line).
    fn native_poll_changed(&self, room: &str, it: &NItem, me: &str) {
        if !polls::looks_like_poll(&it.kind, &it.raw) {
            return;
        }
        if let Some(p) = polls::parse_list_poll(&it.raw) {
            let card = self.native_poll_card(&p, room).unwrap_or_else(|| it.item_id.clone());
            self.native_poll_snapshot(room, &card, &p, it.ts_ms, me);
            return;
        }
        let Some(p) = polls::parse_dm_poll(&it.raw) else { return };
        self.native_poll_snapshot(room, &it.item_id, &p, 0, me);
    }

    /// The poll's card shown for `p`: the item it was first read from, when kept here.
    fn native_poll_card(&self, p: &polls::DmPoll, room: &str) -> Option<String> {
        let id = p.poll_id.as_deref()?;
        self.inbox.setting(&self.skey(&format!("native.poll.{id}"))).filter(|card| self.inbox.event_of(room, card).is_some())
    }

    /// Puts a poll's state on its card `card`, unless the card holds a later one (`at`: when the
    /// item that gave it was sent; 0 for polls whose items aren't taken in turn).
    fn native_poll_snapshot(&self, room: &str, card: &str, p: &polls::DmPoll, at: i64, me: &str) {
        // The card's answers keep their order (Instagram's items reorder them as votes come).
        let kept: Vec<String> = self
            .inbox
            .event_of(room, card)
            .and_then(|ev| self.inbox.db().query_row("SELECT content FROM event WHERE event_id=?", [&ev], |r| r.get::<_, String>(0)).ok())
            .and_then(|c| serde_json::from_str::<Value>(&c).ok())
            .and_then(|c| c[crate::polls::IG]["option_ids"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()))
            .unwrap_or_default();
        let p = &polls::in_order(p, &kept);
        let mut new = polls::dm_poll_content(p, me);
        if at > 0 {
            new[crate::polls::IG]["at"] = json!(at);
        }
        let mut voted = false;
        self.inbox.update_content(room, card, |c| {
            // A read with no time of its own (the app's read of the poll) keeps the card's.
            if at == 0
                && let Some(had) = c.pointer("/com.omnichat.ig_poll/at").cloned()
            {
                new[crate::polls::IG]["at"] = had;
            }
            if c.get(crate::polls::START) == new.get(crate::polls::START) && c.get(crate::polls::IG) == new.get(crate::polls::IG) {
                return false;
            }
            // A vote's line is never made a card; a later state is never taken back.
            if at > 0 && (c.get(crate::polls::START).is_none() && c.get("com.omnichat.ig_poll_words").is_none() || c.pointer("/com.omnichat.ig_poll/at").and_then(Value::as_i64).unwrap_or(0) > at) {
                return false;
            }
            voted = c.get(crate::polls::START).is_some() && super::poll_votes_changed(c, &new);
            let rel = c.get("m.relates_to").cloned();
            *c = new.clone();
            if let Some(r) = rel {
                c["m.relates_to"] = r;
            }
            true
        });
        // Brought down to the time of the vote that changed it, never to now: a poll read again
        // (a sync, the app's read when it is shown) stays where its last vote put it.
        if voted && at > 0 && let Some(ev) = self.inbox.event_of(room, card) {
            self.inbox.poll_to_bottom(room, &ev, at);
        }
        // The same poll as the web client put it together from its lines, before the account
        // logged in as the app: this card is the poll now, that one goes.
        for (_, remote) in self.web_poll_cards(room, &p.question) {
            self.inbox.update_content(room, &remote, |c| {
                if crate::inbox::is_hidden_content(c) {
                    return false;
                }
                c[crate::inbox::HIDDEN] = json!(true);
                true
            });
        }
    }

    /// The question a poll card shows ("" for none).
    fn card_question(c: &Value) -> String {
        c.pointer("/org.matrix.msc3381.poll.start/question/org.matrix.msc1767.text").and_then(Value::as_str).unwrap_or("").trim().to_string()
    }

    /// Whether a question read from the web client's line (cut short, "+..." taken off) is this one.
    fn same_question(web: &str, full: &str) -> bool {
        let (web, full) = (web.trim(), full.trim());
        !web.is_empty() && !full.is_empty() && (full == web || full.starts_with(web))
    }

    /// The chat's poll cards that hold `poll` (`log`: the web client's, put together from lines;
    /// else the app's, with a poll ID): (event id, remote id, content).
    fn poll_cards(&self, room: &str, log: bool) -> Vec<(String, String, Value)> {
        let key = if log { format!("$.\"{}\"", super::poll_log::LOG) } else { format!("$.\"{}\".poll_id", crate::polls::IG) };
        let db = self.inbox.db();
        let Ok(mut st) = db.prepare(&format!(
            "SELECT e.event_id, r.remote_id, e.content FROM event e JOIN rs_message r ON r.event_id=e.event_id
              WHERE e.room_id=? AND e.redacted=0 AND json_extract(e.content, '{key}') IS NOT NULL ORDER BY e.ts DESC"
        )) else {
            return vec![];
        };
        st.query_map([room], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)))
            .map(|rows| rows.flatten().filter_map(|(e, rm, c)| serde_json::from_str(&c).ok().map(|c| (e, rm, c))).collect())
            .unwrap_or_default()
    }

    /// The web client's cards of the poll asked `question`: (event id, remote id).
    fn web_poll_cards(&self, room: &str, question: &str) -> Vec<(String, String)> {
        self.poll_cards(room, true).into_iter().filter(|(_, _, c)| Self::same_question(&Self::card_question(c), question)).map(|(e, r, _)| (e, r)).collect()
    }

    /// A vote tapped on the web client's card of a poll goes to the app's card of the same poll:
    /// its event and the answers by their places there (the web card's answers are their words).
    fn app_card_for(&self, room: &str, web: &Value, answers: &[String]) -> Option<(String, Value, Vec<String>)> {
        let q = Self::card_question(web);
        let (ev, _, c) = self.poll_cards(room, false).into_iter().find(|(_, _, c)| Self::same_question(&q, &Self::card_question(c)))?;
        let list = c.pointer("/org.matrix.msc3381.poll.start/answers").and_then(Value::as_array).cloned().unwrap_or_default();
        let text = |a: &Value| a["org.matrix.msc1767.text"].as_str().unwrap_or("").trim().to_string();
        let mapped: Option<Vec<String>> = answers
            .iter()
            .map(|w| list.iter().find(|a| text(a) == w.trim()).and_then(|a| a["id"].as_str().map(String::from)))
            .collect();
        Some((ev, c, mapped?))
    }

    /// Brings a poll's card up to date from the app's own read of the poll ([polls::parse_app_poll]):
    /// every voter of every answer (the chat's items list only some), and the names and pictures
    /// of every voter ([Native::group_poll_option]). In the background; at most once in `gap_ms`
    /// a poll.
    pub(crate) fn native_poll_refresh(&self, room: &str, card: &str, gap_ms: i64) {
        let Some(n) = self.native() else { return };
        let Some(content) = self.inbox.event_of(room, card).and_then(|ev| self.inbox.db().query_row("SELECT content FROM event WHERE event_id=?", [&ev], |r| r.get::<_, String>(0)).ok()) else { return };
        let Some(poll_id) = serde_json::from_str::<Value>(&content).ok().and_then(|c| c[crate::polls::IG]["poll_id"].as_str().map(String::from)) else { return };
        let key = self.skey(&format!("native.poll_read.{poll_id}"));
        let last: i64 = self.inbox.setting(&key).and_then(|v| v.parse().ok()).unwrap_or(0);
        if now_ms() - last < gap_ms {
            return;
        }
        self.inbox.set_setting(&key, &now_ms().to_string());
        let (me, room, card) = (self.clone(), room.to_string(), card.to_string());
        tokio::spawn(async move {
            // The vote's own item comes before the read has it: a moment first.
            tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
            let read = match n.group_poll(&poll_id).await {
                Ok(v) => v,
                Err(e) => return log::warn!("instagram: poll read: {e}"),
            };
            let Some(mut p) = polls::parse_app_poll(&read, &poll_id) else { return log::warn!("instagram: poll read: no answers") };
            let mine = me.me().unwrap_or_default();
            // Each answer's voters as the app lists them: the people Instagram still shows (an
            // account deleted, or gone from the group, is in the read's IDs but not in the
            // list: reported 28 here for 25 in the app). A list with more pages to it keeps
            // the read's IDs.
            let mut shown = 0usize;
            for o in p.options.iter_mut() {
                if o.voters.as_ref().is_some_and(Vec::is_empty) {
                    continue;
                }
                let Some(oid) = o.id.clone() else { continue };
                let Ok(v) = n.group_poll_option(&poll_id, &oid).await else { continue };
                let listed = polls::option_voters(&v);
                for (pk, name, pic) in &listed {
                    me.inbox.set_member(&room, &Inbox::user_id(NET, pk), name, pic);
                }
                let complete = v.get("next_cursor").is_none_or(Value::is_null);
                let pks: Vec<String> = listed.iter().map(|(pk, _, _)| pk.clone()).collect();
                let Some(ids) = o.voters.clone() else {
                    // The read left this answer's voters out: the list's, when it is whole.
                    if complete {
                        o.count = Some(pks.len() as i64);
                        o.voters = Some(pks);
                    }
                    continue;
                };
                // Our own vote stays even if the list leaves us out.
                let keep: Vec<String> = ids.iter().filter(|id| pks.contains(id) || (**id == mine && o.viewer_voted)).cloned().collect();
                let left = ids.len() - keep.len();
                // A few accounts gone, not a list cut short: else the read's IDs stay.
                if complete && left <= (ids.len() / 10).max(3) {
                    shown += left;
                    o.count = Some(keep.len() as i64);
                    o.voters = Some(keep);
                } else if left > 0 {
                    log::info!("instagram: poll read: an answer's list has {} of {} voters (more pages: {}), the read's kept", keep.len(), ids.len(), !complete);
                }
            }
            if p.options.iter().any(|o| o.count.is_none()) {
                return log::info!("instagram: poll read: an answer's voters are missing, the card is left as it was");
            }
            log::info!(
                "instagram: poll read: {} answers, {} votes, {} not shown by Instagram",
                p.options.len(),
                p.options.iter().map(|o| o.voters.as_ref().map_or(0, Vec::len)).sum::<usize>(),
                shown
            );
            me.native_poll_snapshot(&room, &card, &p, 0, &mine);
        });
    }

    /// An item of the app's group poll not here yet: the poll's card when it is the first one
    /// read (None: stored as the card), else its line (someone voted) under the card, whose
    /// votes it brings up to date. Some(added) when it was taken here.
    fn native_poll_item(&self, room: &str, it: &NItem, me: &str, live: bool) -> Option<bool> {
        let p = polls::parse_list_poll(&it.raw)?;
        let id = p.poll_id.clone()?;
        let Some(card) = self.native_poll_card(&p, room) else {
            self.inbox.set_setting(&self.skey(&format!("native.poll.{id}")), &it.item_id);
            return None;
        };
        self.native_poll_snapshot(room, &card, &p, it.ts_ms, me);
        if live {
            self.native_poll_refresh(room, &card, 3000);
        }
        let line = polls::list_poll_line(&it.raw)?;
        let mine = !me.is_empty() && it.user_id == me;
        let ts = if it.ts_ms > 0 { it.ts_ms } else { now_ms() };
        // Never live: a vote is no message, it neither notifies nor counts as unread.
        let m = NewMessage { room, remote_id: &it.item_id, remote_sender: if mine { "" } else { &it.user_id }, mine, ts, content: notice(&line), status: "sent", live: false };
        Some(self.inbox.add_message(NET, m).is_some())
    }

    /// A view-once item read again: watched elsewhere since (fewer watches left here, never
    /// more), or its photo or video given now when it wasn't before.
    fn native_visual_changed(&self, room: &str, it: &NItem, me: &str, partial: bool) {
        if !is_visual_item(it) {
            return;
        }
        let mine = !me.is_empty() && it.user_id == me;
        let mut new = visual_content(&it.raw);
        if partial && new.get(VIEW_ONCE).is_none() {
            return;
        }
        view_once_for(&mut new, it, me, mine);
        // A seen echo after our first watch is not a second watch. The local
        // counter already spent one of the two views.
        let local_watch = new[REPLAY_LEFT] == true && self.inbox.event_of(room, &it.item_id)
            .and_then(|ev| self.inbox.setting(&format!("vo:{ev}")))
            .and_then(|v| v.parse::<i64>().ok()).is_some_and(|n| n > 0);
        let rank = |s: Option<&str>| match s {
            Some("replayed") => 2,
            Some("viewed") => 1,
            _ => 0,
        };
        self.inbox.update_content(room, &it.item_id, |c| {
            let old = c.get(VIEW_ONCE).and_then(Value::as_str).map(str::to_string);
            let now = new.get(VIEW_ONCE).and_then(Value::as_str);
            match old.as_deref() {
                // Kept as a line: the media, now that it comes.
                None if c.get("body").and_then(Value::as_str) == Some(DISAPPEARING) && now.is_some() => {
                    let rel = c.get("m.relates_to").cloned();
                    *c = new.clone();
                    if let Some(r) = rel {
                        c["m.relates_to"] = r;
                    }
                    true
                }
                Some(o @ ("viewed" | "replayed")) => {
                    // Refresh rotated media URLs without granting another opening.
                    let refresh = rank(now) > 0 && c["msgtype"] == new["msgtype"] && c["url"] != new["url"];
                    if refresh {
                        c["url"] = new["url"].clone();
                    }
                    if rank(now) < rank(Some(o)) && !(o == "replayed" && local_watch) {
                        c[VIEW_ONCE] = json!(now.unwrap_or("opened"));
                        if new[REPLAY_LEFT] == true {
                            c[REPLAY_LEFT] = json!(true);
                        }
                        return true;
                    }
                    refresh
                }
                _ => false,
            }
        });
    }

    /// Votes in a group chat's poll on the app's API ([answers]: the answers' places; none takes
    /// the vote back), as the app does ([polls::DM_POLL_VOTE]); shown at once, the poll at the bottom.
    pub(super) async fn native_vote_poll(&self, room: &str, portal: &str, poll_event: &str, answers: &[String]) -> R<()> {
        let n = self.native().ok_or_else(|| err("Instagram is not connected"))?;
        let content: String = self.inbox.db().query_row("SELECT content FROM event WHERE event_id=?", [poll_event], |r| r.get(0)).map_err(err)?;
        let mut c: Value = serde_json::from_str(&content).map_err(err)?;
        let (mut poll_event, mut answers) = (poll_event.to_string(), answers.to_vec());
        // A card the web client put together (no poll ID): the app's card of the same poll.
        if c[crate::polls::IG]["poll_id"].as_str().is_none() && c.get(super::poll_log::LOG).is_some() {
            let (ev, app, mapped) = self.app_card_for(room, &c, &answers).ok_or_else(|| err("this poll can't be voted in from here yet: open the chat again in a moment"))?;
            (poll_event, c, answers) = (ev, app, mapped);
        }
        let (poll_event, answers) = (poll_event.as_str(), &answers[..]);
        let poll_id = c[crate::polls::IG]["poll_id"].as_str().ok_or_else(|| err("this poll can't be voted in from here"))?;
        let options = polls::vote_options(&c, answers)?;
        n.vote_dm_poll(Self::thread_long(portal), poll_id, &options).await?;
        if let Some((_, remote, _)) = self.inbox.remote_of(poll_event) {
            self.inbox.update_content(room, &remote, |c| {
                polls::apply_own_vote(c, answers);
                true
            });
        }
        self.inbox.poll_to_bottom(room, poll_event, now_ms());
        if let Some((_, remote, _)) = self.inbox.remote_of(poll_event) {
            self.native_poll_refresh(room, &remote, 3000);
        }
        Ok(())
    }

    /// What this account's polls offer: one logged in as the app votes, changes and takes back
    /// its vote ([polls::DM_POLL_VOTE]) and makes polls ([polls::DM_POLL_CREATE]), where several
    /// answers can always be chosen (the app's polls have no single-answer kind), with who chose
    /// what shown.
    pub(crate) fn poll_caps(&self, caps: &mut Value) {
        if self.native_mode() {
            for k in ["vote", "change", "retract", "create", "multiple", "multiple_only", "voters"] {
                caps[k] = json!(true);
            }
        }
    }

    /// Makes a poll in a group chat on the app's API ([polls::DM_POLL_CREATE]); it comes back as
    /// the chat's poll item.
    pub(super) async fn native_create_poll(&self, portal: &str, p: &crate::polls::NewPoll) -> R<()> {
        let n = self.native().ok_or_else(|| err("Instagram is not connected"))?;
        n.create_dm_poll(Self::thread_long(portal), &p.question, &p.answers).await
    }

    /// Votes on a story's poll sticker (`vote`: the answer's index): on the app's API for an
    /// account logged in as the app, else on instagram.com's. Returns Instagram's answer.
    pub(crate) async fn story_poll_vote(&self, media_id: &str, poll_id: &str, vote: u32) -> R<Value> {
        if self.native_mode() {
            let n = self.native().ok_or_else(|| err("Instagram is not connected"))?;
            return n.story_poll_vote(media_id, poll_id, vote).await;
        }
        self.api_post(&format!("media/{media_id}/{poll_id}/story_poll_vote/"), &[("vote", vote.to_string())]).await
    }

    /// Who voted what in a poll on the user's own story (`media_id`: the story's, `poll_id`: its
    /// sticker's), up to 10 pages: `{voters: [{user_id, username, name, pic, vote, ts}],
    /// counts: {"0": n, …}, complete}` (`vote`: the answer's index; `complete`: every page read).
    /// Only with the Android app login: instagram.com has no such call known.
    #[cfg_attr(not(test), allow(dead_code))] // For the story viewer's poll results; no app entry point yet.
    pub(crate) async fn story_poll_voters(&self, media_id: &str, poll_id: &str) -> R<Value> {
        if !self.native_mode() {
            return Err(EngineError::NotYet("story poll voters with the web login".into()));
        }
        let n = self.native().ok_or_else(|| err("Instagram is not connected"))?;
        let mut voters: Vec<Value> = vec![];
        let mut counts = serde_json::Map::new();
        let mut max_id: Option<String> = None;
        for page in 0..10 {
            if page > 0 {
                tokio::time::sleep(crate::client_id::jitter(Duration::from_millis(800), 1.0 / 3.0)).await;
            }
            let p = n.story_poll_voters(media_id, poll_id, max_id.as_deref()).await?;
            for v in p.voters {
                let k = v.vote.to_string();
                counts.insert(k.clone(), json!(counts.get(&k).and_then(Value::as_i64).unwrap_or(0) + 1));
                let name = if v.user.full_name.is_empty() { v.user.username.clone() } else { v.user.full_name.clone() };
                voters.push(json!({ "user_id": v.user.pk, "username": v.user.username, "name": name, "pic": v.user.pic, "vote": v.vote, "ts": v.ts_ms }));
            }
            max_id = p.next_max_id;
            if max_id.is_none() {
                break;
            }
        }
        Ok(json!({ "voters": voters, "counts": counts, "complete": max_id.is_none() }))
    }

    /// Tells Instagram a view-once item was opened here (`replay`: its second watch), on the
    /// app's API; nothing for a web login (no call known). The engine calls it only when ghost
    /// mode doesn't hide view-once openings.
    pub(crate) async fn native_visual_seen(&self, portal: &str, item_id: &str, replay: bool) {
        let Some(n) = self.native() else { return };
        if let Err(e) = n.visual_seen(Self::thread_long(portal), item_id, replay).await {
            log::warn!("instagram (app) view-once seen: {e}");
        }
    }
}

/// A group chat's poll item as the app's poll card; None for an item that isn't a poll. A poll
/// whose question and answers aren't found is a line saying so (its structure, never its
/// words, is logged), except for kinds that have their own line.
fn native_poll(it: &NItem, me: &str) -> Option<Value> {
    if !polls::looks_like_poll(&it.kind, &it.raw) {
        return None;
    }
    if let Some(p) = polls::parse_dm_poll(&it.raw) {
        return Some(polls::dm_poll_content(&p, me));
    }
    if matches!(it.kind.as_str(), "action_log" | "placeholder" | "video_call_event" | "media" | "voice_media" | "raven_media" | "visual_media") {
        return None;
    }
    log::warn!("instagram (app): poll item {:?} not read: {}", it.kind, polls::shape(&it.raw, 0));
    Some(polls::unread_poll())
}

/// A view-once photo or video: its media with how often it may be watched ([VIEW_ONCE]), an
/// ordinary one when kept in the chat, the line [DISAPPEARING] when the item doesn't carry it
/// (seen, or gone).
fn visual_content(raw: &Value) -> Value {
    let Some(v) = visual::visual_of(raw) else { return text(DISAPPEARING) };
    let mut c = media_content(v.media);
    if v.mode == ViewMode::Permanent {
        return c;
    }
    if c.get("url").and_then(Value::as_str).is_none_or(str::is_empty) {
        return text(DISAPPEARING);
    }
    c[VIEW_ONCE] = json!(if v.mode == ViewMode::Replayable { "replayed" } else { "viewed" });
    c
}

/// A view-once item as the user has it: their own can't be opened here ("sent"); one they saw
/// elsewhere has its replay left, or nothing.
fn view_once_for(c: &mut Value, it: &NItem, me: &str, mine: bool) {
    if c.get(VIEW_ONCE).is_none() {
        return;
    }
    if mine {
        c[VIEW_ONCE] = json!("sent");
        return;
    }
    let Some(v) = visual::visual_of(&it.raw) else { return };
    if !me.is_empty() && v.seen_by.iter().any(|s| s == me) {
        if v.mode == ViewMode::Replayable {
            c[VIEW_ONCE] = json!("viewed");
            c[REPLAY_LEFT] = json!(true);
        } else {
            c[VIEW_ONCE] = json!("opened");
        }
    }
}

fn is_visual_item(it: &NItem) -> bool {
    matches!(it.kind.as_str(), "raven_media" | "visual_media")
        || it.raw["visual_media"].is_object() || it.raw["raven_media"].is_object()
}

/// An item as the app's messages are stored: the same content the web client stores where
/// the item gives it simply (text, photo, video, voice), else a plain line saying what it is.
/// None for what the app doesn't show in the thread.
pub(super) fn native_content(it: &NItem) -> Option<Value> {
    let raw = &it.raw;
    let s = |p: &str| raw.pointer(p).and_then(Value::as_str).filter(|x| !x.is_empty()).map(str::to_string);
    let shared = |what: &str, link: Option<String>| text(&match link {
        Some(l) => format!("{what}: {l}"),
        None => what.to_string(),
    });
    match it.kind.as_str() {
        _ if is_visual_item(it) => Some(visual_content(raw)),
        "text" | "link" => it.text.as_deref().filter(|t| !t.is_empty()).map(text),
        "like" => Some(text("❤️")),
        "media" => Some(media_content(raw.get("media").unwrap_or(&Value::Null))),
        "voice_media" => Some(voice_content(raw.pointer("/voice_media/media/audio").unwrap_or(&Value::Null))),
        "animated_media" => Some(match s("/animated_media/images/fixed_height/url") {
            Some(url) => json!({ "msgtype": "m.image", "type": "m.sticker", "body": "GIF", "url": url, "info": { "mimetype": if url.contains(".webp") { "image/webp" } else { "image/gif" } } }),
            None => text("GIF"),
        }),
        // Shared reels and posts: the web client's card (author, caption, picture), filled in
        // and kept fresh by the same reads (`Ig::refresh_room_shares`).
        "clip" => Some(match raw.pointer("/clip/clip").and_then(|m| media_share_card(m, "reel")) {
            Some(card) => card,
            None => shared("🎬 Shared a reel", s("/clip/clip/code").map(|c| format!("https://www.instagram.com/reel/{c}/"))),
        }),
        "media_share" => Some(match raw.get("media_share").and_then(|m| media_share_card(m, "p")) {
            Some(card) => card,
            None => shared("Shared a post", s("/media_share/code").map(|c| format!("https://www.instagram.com/p/{c}/"))),
        }),
        "felix_share" => Some(text("🎬 Shared a video")),
        // A story that mentions the user: the web client's story card, which offers to add it
        // to the user's own story while it lasts.
        "reel_share" if s("/reel_share/type").as_deref() == Some("mention") && story_mention_card(raw).is_some() => story_mention_card(raw),
        "reel_share" => Some(text(&match (s("/reel_share/type").as_deref(), s("/reel_share/text")) {
            (Some("mention"), _) => "Mentioned in a story".to_string(),
            (Some("reaction"), Some(t)) => format!("Reacted to a story: {t}"),
            (_, Some(t)) => format!("Replied to a story: {t}"),
            _ => "Shared a story".to_string(),
        })),
        "story_share" => Some(text("Shared a story")),
        "profile" => Some(text(&match s("/profile/username") {
            Some(u) => format!("Shared a profile: @{u}"),
            None => "Shared a profile".to_string(),
        })),
        "location" => Some(text("📍 Shared a location")),
        // Group events ("named the group", "left"); those the app hides (a like's own line) stay hidden.
        "action_log" => {
            let hidden = raw.get("hide_in_thread").is_some_and(|h| h.as_bool().unwrap_or(false) || h.as_i64().unwrap_or(0) != 0);
            if hidden { None } else { s("/action_log/description").map(|d| notice(&d)) }
        }
        "placeholder" => s("/placeholder/message").map(|m| notice(&m)),
        // A call's line in the chat ("Video chat ended", "Missed audio call").
        "video_call_event" => Some(notice(&format!("📞 {}", s("/video_call_event/description").unwrap_or_else(|| "Call".into())))),
        // Shared cards (XMA): a list whose first card links to what was shared (an http(s) link
        // or an instagram:// one, which only the app opens).
        k if k.starts_with("xma") => {
            let card = raw.get(k).and_then(|v| v.as_array().and_then(|a| a.first()).or(Some(v)));
            if let Some(c) = card.and_then(xma_card) {
                return Some(c);
            }
            let link = card.and_then(|c| c.get("target_url")).and_then(Value::as_str).filter(|u| u.starts_with("http")).map(str::to_string);
            let what = match k {
                "xma_clip" | "xma_reel_share" => "🎬 Shared a reel",
                "xma_story_share" => "Shared a story",
                "xma_link" => "🔗 Shared a link",
                _ => "Shared a post",
            };
            Some(shared(what, link))
        }
        k if k.contains("share") => Some(text("Shared a post")),
        // Its shape logged once per kind and run, as the web client does (never its words).
        other => {
            super::note_unknown(&format!("app:{other}"), raw);
            Some(notice("Message not shown in Mosaik yet"))
        }
    }
}

fn text(body: &str) -> Value {
    json!({ "msgtype": "m.text", "body": body })
}

/// A shared post or reel's card out of its media (`path`: "p" or "reel"), as the web client
/// makes it (`share_content`): its link as the text, the author and their photo, the caption,
/// the first picture. None without a code.
fn media_share_card(m: &Value, path: &str) -> Option<Value> {
    let code = m.get("code").and_then(Value::as_str).filter(|c| !c.is_empty() && c.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-'))?;
    let url = format!("https://www.instagram.com/{path}/{code}/");
    let shown = m.pointer("/carousel_media/0").unwrap_or(m);
    let list = shown.pointer("/image_versions2/candidates").and_then(Value::as_array).cloned().unwrap_or_default();
    let image = best_candidate(&list);
    let str_at = |p: &str| m.pointer(p).and_then(Value::as_str).unwrap_or("").to_string();
    let (author, caption) = (str_at("/user/username"), str_at("/caption/text"));
    let mut card = serde_json::Map::new();
    card.insert("author".into(), json!(author));
    card.insert("author_avatar".into(), json!(str_at("/user/profile_pic_url")));
    card.insert("caption".into(), json!(caption));
    card.insert("image".into(), json!(if image.starts_with("https://") { image.as_str() } else { "" }));
    for (k, from) in [("w", "original_width"), ("h", "original_height")] {
        if let Some(n) = shown.get(from).and_then(Value::as_i64).filter(|n| *n > 0) {
            card.insert(k.into(), json!(n));
        }
    }
    let mut preview = serde_json::Map::new();
    preview.insert("og:title".into(), json!(author));
    preview.insert("og:description".into(), json!(caption));
    preview.insert("og:image".into(), card["image"].clone());
    Some(super::share_content(&url, card, preview, ""))
}

/// A story mention's card, as the web client makes it from its `MONTAGE_SHARE_XMA`: the story's
/// link (`/stories/<author>/<pk>/?reel_id=<owner>`, what the app's story actions read), the
/// author, the picture, `mention` set. None without the story's ids.
fn story_mention_card(raw: &Value) -> Option<Value> {
    let r = raw.get("reel_share")?;
    let m = r.get("media")?;
    let id = |v: Option<&Value>| v.and_then(|x| x.as_str().map(str::to_string).or_else(|| x.as_u64().map(|n| n.to_string()))).filter(|x| !x.is_empty() && x.bytes().all(|b| b.is_ascii_digit()));
    let pk = id(m.get("pk")).or_else(|| m.get("id").and_then(Value::as_str).and_then(|i| i.split('_').next()).and_then(|p| id(Some(&json!(p)))))?;
    let owner = id(r.get("reel_owner_id")).or_else(|| id(m.pointer("/user/pk")))?;
    let author = m.pointer("/user/username").and_then(Value::as_str).filter(|u| !u.is_empty() && u.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.'))?;
    let list = m.pointer("/image_versions2/candidates").and_then(Value::as_array).cloned().unwrap_or_default();
    let image = best_candidate(&list);
    let mut card = serde_json::Map::new();
    card.insert("author".into(), json!(author));
    card.insert("author_avatar".into(), json!(m.pointer("/user/profile_pic_url").and_then(Value::as_str).unwrap_or("")));
    card.insert("image".into(), json!(if image.starts_with("https://") { image.as_str() } else { "" }));
    let mut preview = serde_json::Map::new();
    preview.insert("og:title".into(), json!(author));
    preview.insert("og:image".into(), card["image"].clone());
    let mut c = super::share_content(&format!("https://www.instagram.com/stories/{author}/{pk}/?reel_id={owner}"), card, preview, "");
    c[super::SHARE]["mention"] = json!(true);
    Some(c)
}

/// A shared card (XMA) as the web client shows it: a web link (posts, reels, profiles, outside
/// links) with its picture, header and words. None when its link is not a web one (an
/// `instagram://` link only the app opens).
fn xma_card(x: &Value) -> Option<Value> {
    let s = |k: &str| x.get(k).and_then(Value::as_str).filter(|v| !v.is_empty()).map(str::to_string);
    let url = s("target_url").map(|u| super::plain_link(&u)).filter(|u| u.starts_with("https://") || u.starts_with("http://"))?;
    let image = s("preview_url").filter(|u| u.starts_with("https://")).unwrap_or_default();
    let title = s("header_title_text").or_else(|| s("title_text")).unwrap_or_default();
    let caption = s("caption_body_text").or_else(|| s("subtitle_text")).unwrap_or_default();
    let mut card = serde_json::Map::new();
    card.insert("author".into(), json!(s("header_title_text").unwrap_or_default()));
    card.insert("author_avatar".into(), json!(s("header_icon_url").filter(|u| u.starts_with("https://")).unwrap_or_default()));
    card.insert("caption".into(), json!(caption));
    card.insert("image".into(), json!(image));
    let mut preview = serde_json::Map::new();
    preview.insert("og:title".into(), json!(title));
    preview.insert("og:description".into(), json!(caption));
    preview.insert("og:image".into(), json!(image));
    Some(super::share_content(&url, card, preview, ""))
}

fn notice(body: &str) -> Value {
    json!({ "msgtype": "m.notice", "body": body })
}

/// A photo or video item's media, as the web client stores them (a line when no link).
fn media_content(m: &Value) -> Value {
    let list = |p: &str| m.pointer(p).and_then(Value::as_array).cloned().unwrap_or_default();
    let dim = |k: &str| m.get(k).and_then(Value::as_i64).unwrap_or(0);
    if m.get("media_type").and_then(Value::as_i64) == Some(2) {
        let url = best_candidate(&list("/video_versions"));
        if url.is_empty() {
            return text("🎥 Video");
        }
        return json!({ "msgtype": "m.video", "body": "Video", "url": url, "info": { "mimetype": "video/mp4" } });
    }
    let url = best_candidate(&list("/image_versions2/candidates"));
    if url.is_empty() {
        return text("📷 Photo");
    }
    json!({ "msgtype": "m.image", "body": "Photo", "url": url, "info": { "w": dim("original_width"), "h": dim("original_height"), "mimetype": "image/jpeg" } })
}

/// A voice message, as the web client stores them (a line when no link).
fn voice_content(a: &Value) -> Value {
    let Some(url) = a.get("audio_src").and_then(Value::as_str).filter(|u| !u.is_empty()) else {
        return text("🎤 Voice message");
    };
    let ms = a.get("duration").and_then(Value::as_i64).unwrap_or(0);
    let wave: Vec<i64> = a.get("waveform_data").and_then(Value::as_array).map(|w| w.iter().map(|x| (x.as_f64().unwrap_or(0.0) * 1024.0) as i64).collect()).unwrap_or_default();
    json!({ "msgtype": "m.audio", "body": "Voice message", "url": url, "info": { "duration": ms, "mimetype": "audio/mp4" },
            "org.matrix.msc3245.voice": {}, "org.matrix.msc1767.audio": { "duration": ms, "waveform": wave } })
}

#[cfg(test)]
mod tests {
    use super::super::native::direct::{parse_inbox, parse_item, parse_thread};
    use std::sync::Mutex;
    use super::*;

    struct Quiet;
    impl crate::inbox::ChangeListener for Quiet {
        fn on_change(&self, _: String) {}
    }

    const ME: &str = "1111";
    const TID: &str = "340282366841710300949128100000000001";

    fn account(name: &str, slot: u32) -> (std::path::PathBuf, Ig) {
        let dir = std::env::temp_dir().join(format!("omni-ig-native-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let inbox = Arc::new(Inbox::open(&dir, Arc::new(Quiet)).unwrap());
        let ig = Ig::new(inbox, slot);
        ig.inbox.set_setting(&ig.skey("user_id"), ME);
        ig.set_native_mode(true);
        (dir, ig)
    }

    /// Live check of the whole native path on the session `native::tests::live_login` saved:
    /// connect in native mode, the inbox read and stored, the threads read again in the
    /// background for a few seconds, then disconnect. Reads only (nothing is sent). Prints
    /// counts, never message text. Run with:
    ///   IG_LIVE_DIR=... cargo test --lib ig::native_sync::tests::live_native_connect -- --ignored --nocapture
    /// Live check of what the premium features need on the app's session: the Reels tab's
    /// first two pages (counts, whether videos come), a private API call through `api_get`
    /// (the account's own profile), and the latest photo, video and voice note downloaded
    /// from the CDN (sizes, never contents). Run with:
    ///   IG_LIVE_DIR=... cargo test --lib ig::native_sync::tests::live_native_extras -- --ignored --nocapture
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "hits the live Instagram servers"]
    async fn live_native_extras() {
        let Ok(dir) = std::env::var("IG_LIVE_DIR") else {
            return println!("(set IG_LIVE_DIR to the directory live_login used)");
        };
        // SAFETY: set before the account's tasks start, which read it.
        unsafe { std::env::set_var("MOSAIK_IG_NO_LIVE", "1") };
        let inbox = Arc::new(Inbox::open(std::path::Path::new(&dir), Arc::new(Quiet)).unwrap());
        let ig = Ig::new(inbox, 0);
        ig.set_native_mode(true);
        if let Err(e) = ig.connect(None).await {
            return println!("CONNECT error: {e}");
        }
        let mut next = String::new();
        for page in 0..2 {
            match ig.native_reels(&next).await {
                Ok(v) => {
                    let p = crate::engine_ig::media_page(&v);
                    let posts = p["posts"].as_array().cloned().unwrap_or_default();
                    let videos = posts.iter().filter(|x| x.to_string().contains(".mp4")).count();
                    println!("REELS page {page}: {} reels ({} edges), {videos} with a video, next: {}", posts.len(), v["edges"].as_array().map_or(0, Vec::len), !p["next"].as_str().unwrap_or("").is_empty());
                    next = p["next"].as_str().unwrap_or("").to_string();
                }
                Err(e) => println!("REELS error: {e}"),
            }
            if next.is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
        let me = ig.me().unwrap_or_default();
        match ig.api_get(&format!("users/{me}/info/"), &[]).await {
            Ok(v) => println!("API_GET users/<me>/info: ok, user given: {}", v.get("user").is_some()),
            Err(e) => println!("API_GET error: {e}"),
        }
        for kind in ["m.image", "m.video", "m.audio"] {
            let url: Option<String> = ig
                .inbox
                .db()
                .query_row("SELECT json_extract(content,'$.url') FROM event WHERE json_extract(content,'$.msgtype')=? AND json_extract(content,'$.url') LIKE 'https://%' ORDER BY ts DESC LIMIT 1", [kind], |r| r.get(0))
                .ok();
            let Some(url) = url else {
                println!("CDN {kind}: none stored");
                continue;
            };
            match ig.fetch_cdn(&url).await {
                Ok(b) => println!("CDN {kind}: {} bytes, starts {:02x?}", b.len(), &b[..b.len().min(8)]),
                Err(e) => println!("CDN {kind}: error {e}"),
            }
        }
        ig.disconnect();
    }

    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "hits the live Instagram servers"]
    async fn live_native_connect() {
        let Ok(dir) = std::env::var("IG_LIVE_DIR") else {
            println!("(set IG_LIVE_DIR to the directory live_login used)");
            return;
        };
        let inbox = Arc::new(Inbox::open(std::path::Path::new(&dir), Arc::new(Quiet)).unwrap());
        let ig = Ig::new(inbox, 0);
        ig.set_native_mode(true);
        match ig.connect(None).await {
            Ok(()) => println!("CONNECT OK: state {}", ig.bridge_state()),
            Err(e) => {
                println!("CONNECT error: {e} (state {})", ig.bridge_state());
                return;
            }
        }
        tokio::time::sleep(Duration::from_secs(12)).await;
        ig.disconnect();
        let db = ig.inbox.db();
        let rooms: i64 = db.query_row("SELECT count(*) FROM room WHERE network=?", [NET], |r| r.get(0)).unwrap_or(-1);
        let events: i64 = db
            .query_row("SELECT count(*) FROM event e JOIN room r ON r.room_id=e.room_id WHERE r.network=?", [NET], |r| r.get(0))
            .unwrap_or(-1);
        let mut st = db
            .prepare("SELECT coalesce(json_extract(e.content,'$.msgtype'),'?'), count(*) FROM event e JOIN room r ON r.room_id=e.room_id WHERE r.network=? GROUP BY 1")
            .unwrap();
        let kinds: Vec<(String, i64)> = st.query_map([NET], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().flatten().collect();
        let named: i64 = db.query_row("SELECT count(*) FROM room WHERE network=? AND name<>''", [NET], |r| r.get(0)).unwrap_or(-1);
        println!("STORED: {rooms} chats ({named} named), {events} messages, by type {kinds:?}");
    }

    /// Live check of the receipts in the chat with `IG_SEND_TO` (a username), reads only: when
    /// our last item was sent, how far the other person has seen, and whether the stored chat
    /// shows it. Run with:
    ///   IG_LIVE_DIR=... IG_SEND_TO=name cargo test --lib ig::native_sync::tests::live_native_seen -- --ignored --nocapture
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "hits the live Instagram servers"]
    async fn live_native_seen() {
        let (Ok(dir), Ok(to)) = (std::env::var("IG_LIVE_DIR"), std::env::var("IG_SEND_TO")) else {
            println!("(set IG_LIVE_DIR and IG_SEND_TO)");
            return;
        };
        let inbox = Arc::new(Inbox::open(std::path::Path::new(&dir), Arc::new(Quiet)).unwrap());
        let ig = Ig::new(inbox, 0);
        ig.set_native_mode(true);
        ig.connect(None).await.expect("connect");
        let (room, portal): (String, String) = ig
            .inbox
            .db()
            .query_row(
                "SELECT r.room_id, r.portal_id FROM room r JOIN member m ON m.room_id=r.room_id JOIN profile p ON p.user_id=m.user_id
                 WHERE r.network=? AND json_extract(p.extra,'$.username')=? LIMIT 1",
                rusqlite::params![NET, to],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .expect("no chat with that username here");
        let n = ig.native().expect("native client");
        let t = n.thread(Ig::thread_long(&portal), None, 10).await.expect("thread read");
        ig.store_native_thread(&t, false);
        let me = ig.me().unwrap_or_default();
        let mine = t.items.iter().filter(|i| i.user_id == me).map(|i| i.ts_ms).max().unwrap_or(0);
        let theirs = t.read_upto.iter().filter(|(w, _)| *w != me).map(|(_, ts)| *ts).max().unwrap_or(0);
        println!("SEEN: our last item at {mine}, they saw up to {theirs} -> {}", if theirs >= mine && mine > 0 { "SEEN" } else { "not seen yet" });
        let stored: i64 = ig
            .inbox
            .db()
            .query_row("SELECT count(*) FROM receipt WHERE room_id=?", [&room], |r| r.get(0))
            .unwrap_or(-1);
        println!("  receipts stored for the chat: {stored}");
        ig.disconnect();
    }

    /// Live check of what the app's API sends, in the chat with `IG_SEND_TO` (a username) only:
    /// a text, a ❤️ on it then taken back, and a second text unsent. Each step is checked by
    /// reading the thread again. Sends real messages: run it only with the other person's
    /// agreement. Run with:
    ///   IG_LIVE_DIR=... IG_SEND_TO=name cargo test --lib ig::native_sync::tests::live_native_send -- --ignored --nocapture
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "sends real messages on Instagram"]
    async fn live_native_send() {
        let (Ok(dir), Ok(to)) = (std::env::var("IG_LIVE_DIR"), std::env::var("IG_SEND_TO")) else {
            println!("(set IG_LIVE_DIR and IG_SEND_TO)");
            return;
        };
        let inbox = Arc::new(Inbox::open(std::path::Path::new(&dir), Arc::new(Quiet)).unwrap());
        let ig = Ig::new(inbox, 0);
        ig.set_native_mode(true);
        ig.connect(None).await.expect("connect");
        let portal: String = ig
            .inbox
            .db()
            .query_row(
                "SELECT r.portal_id FROM room r JOIN member m ON m.room_id=r.room_id JOIN profile p ON p.user_id=m.user_id
                 WHERE r.network=? AND json_extract(p.extra,'$.username')=? LIMIT 1",
                rusqlite::params![NET, to],
                |r| r.get(0),
            )
            .expect("no chat with that username here");
        let tid = Ig::thread_long(&portal).to_string();
        let n = ig.native().expect("native client");
        let pause = || tokio::time::sleep(Duration::from_secs(3));
        let items = |n: Arc<Native>, tid: String| async move { n.thread(&tid, None, 10).await.expect("thread read").items };

        let a = ig.send_text(&portal, "Petit test d'envoi depuis Mosaik (1/2)", None).await;
        println!("SEND TEXT: {}", if a.is_ok() { "ok" } else { "FAILED" });
        let a = match a {
            Ok(id) => id,
            Err(e) => return println!("  error: {e}"),
        };
        pause().await;
        let seen = items(n.clone(), tid.clone()).await;
        println!("  in the thread: {}", seen.iter().any(|i| i.item_id == a));

        let r = ig.react(&portal, &a, "❤️", "").await;
        println!("REACT: {}", r.as_ref().map(|_| "ok".to_string()).unwrap_or_else(|e| format!("FAILED: {e}")));
        pause().await;
        let has = |items: &[NItem]| items.iter().find(|i| i.item_id == a).map(|i| i.reactions.iter().any(|x| x.emoji == "❤️")).unwrap_or(false);
        println!("  reaction in the thread: {}", has(&items(n.clone(), tid.clone()).await));

        let r = ig.react(&portal, &a, "", "❤️").await;
        println!("UNREACT: {}", r.as_ref().map(|_| "ok".to_string()).unwrap_or_else(|e| format!("FAILED: {e}")));
        pause().await;
        println!("  reaction still in the thread: {}", has(&items(n.clone(), tid.clone()).await));

        let b = ig.send_text(&portal, "(2/2) Ce message va être retiré", None).await;
        println!("SEND TEXT 2: {}", if b.is_ok() { "ok" } else { "FAILED" });
        if let Ok(b) = b {
            pause().await;
            let u = ig.unsend(&portal, &b).await;
            println!("UNSEND: {}", u.as_ref().map(|_| "ok".to_string()).unwrap_or_else(|e| format!("FAILED: {e}")));
            pause().await;
            println!("  still in the thread: {}", items(n.clone(), tid.clone()).await.iter().any(|i| i.item_id == b));
        }
        ig.mark_read(&portal, &a).await;
        println!("MARK READ: sent");
        ig.disconnect();
    }

    /// A file ffmpeg makes from its built-in sources (`None` without ffmpeg).
    fn ffmpeg(args: &[&str], out: &std::path::Path) -> Option<Vec<u8>> {
        let ok = std::process::Command::new("ffmpeg").args(["-y", "-loglevel", "error"]).args(args).arg(out).status().ok()?.success();
        if ok { std::fs::read(out).ok() } else { None }
    }

    /// Live check of the media sends, in the chat with `IG_SEND_TO` (a username) only: a short
    /// line saying what follows, a plain blue 320x320 photo, then (when ffmpeg is there, or
    /// `IG_VOICE_FILE` names an .m4a) a 2 s plain-colour video and a 1.5 s tone as a voice
    /// message. Each is looked for in the thread afterwards. Sends real messages: run it only
    /// with the other person's agreement. Run with:
    ///   IG_LIVE_DIR=... IG_SEND_TO=name cargo test --lib ig::native_sync::tests::live_native_send_media -- --ignored --nocapture
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "sends real messages on Instagram"]
    async fn live_native_send_media() {
        let (Ok(dir), Ok(to)) = (std::env::var("IG_LIVE_DIR"), std::env::var("IG_SEND_TO")) else {
            println!("(set IG_LIVE_DIR and IG_SEND_TO)");
            return;
        };
        let inbox = Arc::new(Inbox::open(std::path::Path::new(&dir), Arc::new(Quiet)).unwrap());
        let ig = Ig::new(inbox, 0);
        ig.set_native_mode(true);
        ig.connect(None).await.expect("connect");
        let portal: String = ig
            .inbox
            .db()
            .query_row(
                "SELECT r.portal_id FROM room r JOIN member m ON m.room_id=r.room_id JOIN profile p ON p.user_id=m.user_id
                 WHERE r.network=? AND json_extract(p.extra,'$.username')=? LIMIT 1",
                rusqlite::params![NET, to],
                |r| r.get(0),
            )
            .expect("no chat with that username here");
        let tid = Ig::thread_long(&portal).to_string();
        let n = ig.native().expect("native client");

        let line = ig.send_text(&portal, "Petit test d'envoi de photo, vidéo et vocal depuis Mosaik", None).await;
        println!("SEND TEXT: {}", line.as_ref().map(|_| "ok".to_string()).unwrap_or_else(|e| format!("FAILED: {e}")));

        let mut jpeg = Vec::new();
        image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(320, 320, image::Rgb([58, 123, 213])))
            .write_to(&mut std::io::Cursor::new(&mut jpeg), image::ImageFormat::Jpeg)
            .unwrap();
        let tmp = std::env::temp_dir().join(format!("omni-ig-live-media-{}", std::process::id()));
        std::fs::create_dir_all(&tmp).unwrap();
        let video = ffmpeg(&["-f", "lavfi", "-i", "color=c=0x3a7bd5:s=320x320:d=2:r=25", "-c:v", "libx264", "-pix_fmt", "yuv420p", "-movflags", "+faststart"], &tmp.join("v.mp4"));
        let voice = match std::env::var("IG_VOICE_FILE") {
            Ok(p) => std::fs::read(p).ok(),
            Err(_) => ffmpeg(&["-f", "lavfi", "-i", "sine=frequency=440:duration=1.5", "-c:a", "aac", "-b:a", "64k"], &tmp.join("v.m4a")),
        };
        let mut sent: Vec<(&str, String)> = Vec::new();
        let mut send = async |what: &'static str, data: Vec<u8>, name: &str, mime: &str, voice: bool| {
            let r = ig.send_media(&portal, data, name, mime, voice).await;
            println!("SEND {what}: {}", r.as_ref().map(|id| format!("ok ({id})")).unwrap_or_else(|e| format!("FAILED: {e}")));
            if let Ok(id) = r {
                sent.push((what, id));
            }
            tokio::time::sleep(Duration::from_secs(3)).await;
        };
        send("PHOTO", jpeg, "blue.jpg", "image/jpeg", false).await;
        match video {
            Some(v) => send("VIDEO", v, "blue.mp4", "video/mp4", false).await,
            None => println!("SEND VIDEO: skipped (no ffmpeg)"),
        }
        match voice {
            Some(v) => send("VOICE", v, "tone.m4a", "audio/mp4", true).await,
            None => println!("SEND VOICE: skipped (no ffmpeg nor IG_VOICE_FILE)"),
        }
        let _ = std::fs::remove_dir_all(&tmp);
        let items = n.thread(&tid, None, 10).await.expect("thread read").items;
        for (what, id) in &sent {
            let kind = items.iter().find(|i| i.item_id == *id).map(|i| i.kind.clone());
            println!("  {what} in the thread: {}", kind.map(|k| format!("yes, as {k:?}")).unwrap_or_else(|| "no".into()));
        }
        ig.disconnect();
    }

    fn item(id: u64, user: &str, ts_s: i64, body: Value) -> Value {
        let mut v = json!({ "item_id": id.to_string(), "user_id": user, "timestamp": ts_s * 1_000_000 });
        v.as_object_mut().unwrap().extend(body.as_object().unwrap().clone());
        v
    }

    /// A group with Alice and Bob: Alice's text, Bob's photo, my reply to Alice, a hidden
    /// action log (newest first, as the API gives them).
    fn group(items: Vec<Value>, activity_s: i64, has_older: bool) -> Value {
        json!({
            "thread_id": TID, "thread_v2_id": "17890000000000001", "thread_title": "Friends", "is_group": true,
            "users": [
                { "pk": 2222, "username": "alice", "full_name": "Alice", "profile_pic_url": "https://example.invalid/a.jpg" },
                { "pk": "3333", "username": "bob", "full_name": "" }
            ],
            "last_activity_at": activity_s * 1_000_000,
            "items": items, "has_older": has_older, "oldest_cursor": "31958491200000000000000000000000001",
            "muted": true, "is_pin": false,
            "last_seen_at": { "2222": { "timestamp": (1_765_600_003_i64 * 1_000_000).to_string() }, "1111": { "timestamp": 1_765_600_003_i64 * 1_000_000 } },
            "marked_as_unread": false
        })
    }

    fn first_items() -> Vec<Value> {
        vec![
            item(4, "2222", 1_765_600_004, json!({ "item_type": "action_log", "hide_in_thread": 1, "action_log": { "description": "Alice liked a message" } })),
            item(3, ME, 1_765_600_003, json!({ "item_type": "text", "text": "hi Alice", "replied_to_message": { "item_id": "1" } })),
            item(2, "3333", 1_765_600_002, json!({ "item_type": "media", "media": { "media_type": 1, "original_width": 1080, "original_height": 720,
                "image_versions2": { "candidates": [{ "url": "https://example.invalid/p.jpg", "width": 1080, "height": 720 }] } } })),
            item(1, "2222", 1_765_600_001, json!({ "item_type": "text", "text": "hello" })),
        ]
    }

    fn page(threads: Vec<Value>) -> NInbox {
        parse_inbox(&json!({ "inbox": { "threads": threads, "has_older": false }, "viewer": { "pk": ME, "username": "me" } }))
    }

    /// (sender, content) of a room's messages, oldest first.
    fn messages(ig: &Ig, room: &str) -> Vec<(String, Value)> {
        let db = ig.inbox.db();
        let mut st = db.prepare("SELECT sender, content FROM event WHERE room_id=? AND state_key IS NULL ORDER BY ts").unwrap();
        st.query_map([room], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))).unwrap().flatten().map(|(s, c)| (s, serde_json::from_str(&c).unwrap())).collect()
    }

    fn room_of(ig: &Ig) -> (String, String, String, bool, i64) {
        ig.inbox
            .db()
            .query_row("SELECT room_id, portal_id, name, is_dm, unread FROM room WHERE network=? AND login_id=?", [NET, ME], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))
            .unwrap()
    }

    #[test]
    fn an_inbox_page_becomes_rooms_and_messages() {
        let (dir, ig) = account("store", 0);
        let rereads = ig.store_native_inbox(&page(vec![group(first_items(), 1_765_600_004, true)]), false);
        assert!(rereads.is_empty(), "first sight is not read again");
        let (room, portal, name, is_dm, unread) = room_of(&ig);
        assert_eq!(portal, format!("17890000000000001|{TID}"));
        assert_eq!((name.as_str(), is_dm, unread), ("Friends", false, 0), "history counts nothing unread");
        let alice = Inbox::user_id(NET, "2222");
        let bob = Inbox::user_id(NET, "3333");
        let members: Vec<(String, String)> = {
            let db = ig.inbox.db();
            let mut st = db.prepare("SELECT user_id, displayname FROM member WHERE room_id=? ORDER BY user_id").unwrap();
            st.query_map([&room], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().flatten().collect()
        };
        assert_eq!(members, vec![(alice.clone(), "Alice".to_string()), (bob.clone(), "bob".to_string())]);
        let extra: String = ig.inbox.db().query_row("SELECT extra FROM profile WHERE user_id=?", [&alice], |r| r.get(0)).unwrap();
        let extra: Value = serde_json::from_str(&extra).unwrap();
        assert_eq!((extra["igid"].as_str(), extra["username"].as_str()), (Some("2222"), Some("alice")));

        let m = messages(&ig, &room);
        assert_eq!(m.len(), 3, "the hidden action log is not shown");
        assert_eq!((m[0].0.as_str(), m[0].1["body"].as_str()), (alice.as_str(), Some("hello")));
        assert_eq!((m[1].0.as_str(), m[1].1["msgtype"].as_str(), m[1].1["url"].as_str()), (bob.as_str(), Some("m.image"), Some("https://example.invalid/p.jpg")));
        assert_eq!(m[1].1["info"]["w"], 1080);
        assert_eq!((m[2].0.as_str(), m[2].1["body"].as_str()), (crate::inbox::ME, Some("hi Alice")));
        let replied = ig.inbox.event_of(&room, "1").unwrap();
        assert_eq!(m[2].1["m.relates_to"]["m.in_reply_to"]["event_id"].as_str(), Some(replied.as_str()));
        // Alice's receipt, and the chat muted as in the app.
        let seen: String = ig.inbox.db().query_row("SELECT event_id FROM receipt WHERE room_id=? AND user_id=?", [&room, &alice], |r| r.get(0)).unwrap();
        assert_eq!(seen, ig.inbox.event_of(&room, "3").unwrap());
        let muted: i64 = ig.inbox.db().query_row("SELECT muted_until FROM room WHERE room_id=?", [&room], |r| r.get(0)).unwrap();
        assert_eq!(muted, -1);
        assert_eq!(ig.inbox.setting(&format!("ig.native_older.{room}")).as_deref(), Some("31958491200000000000000000000000001"));

        // The same page again: nothing doubled, nothing to read again.
        assert!(ig.store_native_inbox(&page(vec![group(first_items(), 1_765_600_004, true)]), true).is_empty());
        assert_eq!(messages(&ig, &room).len(), 3);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn later_items_are_live_and_gaps_are_read_again() {
        let (dir, ig) = account("live", 0);
        ig.store_native_inbox(&page(vec![group(first_items(), 1_765_600_004, true)]), false);
        // A new item from Alice, the page still holding known ones: stored, notified, not read again.
        let mut items = first_items();
        items.insert(0, item(5, "2222", 1_765_600_010, json!({ "item_type": "like" })));
        let rereads = ig.store_native_inbox(&page(vec![group(items, 1_765_600_010, true)]), true);
        assert!(rereads.is_empty());
        let (room, _, _, _, unread) = room_of(&ig);
        assert_eq!(unread, 1, "a live message counts");
        assert_eq!(messages(&ig, &room).last().unwrap().1["body"].as_str(), Some("❤️"));
        // A page of items all new, with older ones behind: the thread is read again.
        let items: Vec<Value> = (6..=9).rev().map(|i| item(i, "3333", 1_765_600_000 + 10 * i as i64, json!({ "item_type": "text", "text": format!("m{i}") }))).collect();
        let rereads = ig.store_native_inbox(&page(vec![group(items, 1_765_600_090, true)]), true);
        assert_eq!(rereads.len(), 1);
        assert_eq!((rereads[0].0.as_str(), rereads[0].1.as_str(), rereads[0].3), (room.as_str(), TID, 1_765_600_090_000));
        // Its activity is noted only once read.
        assert_eq!(ig.inbox.setting(&format!("ig.act.{room}")).as_deref(), Some("1765600010000"));
        assert_eq!(messages(&ig, &room).len(), 8);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// More came while offline than a page holds: every page down to what the chat had is read,
    /// also after a read that failed; past the cap, scrolling up goes on from there.
    #[test]
    fn a_gap_is_read_down_to_the_messages_the_chat_had() {
        let (dir, ig) = account("gap", 0);
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let t = |id: u64| item(id, "2222", 1_765_600_000 + id as i64, json!({ "item_type": "text", "text": format!("m{id}") }));
        // The thread's items from `top` down, `n` of them; the cursor is the next one's id.
        let thread = move |top: u64, n: u64| {
            let low = top.saturating_sub(n - 1).max(1);
            json!({ "thread_id": "77", "users": [{ "pk": "2222", "username": "alice" }], "items": (low..=top).rev().map(t).collect::<Vec<_>>(),
                    "last_activity_at": (1_765_600_000 + top as i64) * 1_000_000, "has_older": low > 1, "oldest_cursor": (low - 1).to_string() })
        };
        let asked: Arc<Mutex<Vec<String>>> = Arc::default();
        let read = |top: u64, fail_at: Option<usize>| {
            let asked = asked.clone();
            move |c: Option<String>| {
                let mut a = asked.lock().unwrap();
                let fail = Some(a.len()) == fail_at;
                a.push(c.clone().unwrap_or_default());
                let from = c.map_or(top, |c| c.parse().unwrap());
                async move { if fail { Err(err("HTTP 500")) } else { Ok(parse_thread(&thread(from, 20)).unwrap()) } }
            }
        };
        let missing = |ig: &Ig, room: &str, from: u64, to: u64| (from..=to).filter(|i| ig.inbox.event_of(room, &i.to_string()).is_none()).count();

        // Item 5 is the last one here; 70 more come while offline.
        assert!(ig.store_native_inbox(&page(vec![thread(5, 1)]), false).is_empty());
        let (room, ..) = room_of(&ig);
        let first_cursor = ig.inbox.setting(&format!("ig.native_older.{room}"));
        assert_eq!(ig.store_native_inbox(&page(vec![thread(75, 1)]), true).len(), 1);
        // The second page fails: the chat is read again at the next inbox read, though the
        // page's own item is here now.
        assert!(rt.block_on(ig.native_catch_up(&room, true, Duration::ZERO, read(75, Some(1)))).is_err());
        assert!(missing(&ig, &room, 5, 75) > 0);
        assert_eq!(ig.store_native_inbox(&page(vec![thread(75, 1)]), true).len(), 1);
        asked.lock().unwrap().clear();
        rt.block_on(ig.native_catch_up(&room, true, Duration::ZERO, read(75, None))).unwrap();
        assert_eq!(*asked.lock().unwrap(), ["", "55", "35", "15"]);
        assert_eq!(missing(&ig, &room, 5, 75), 0, "nothing missing in between");
        assert_eq!(ig.inbox.setting(&format!("ig.native_older.{room}")), first_cursor);
        assert!(ig.store_native_inbox(&page(vec![thread(75, 1)]), true).is_empty(), "joined: not read again");
        // No gap: one page, as before.
        asked.lock().unwrap().clear();
        rt.block_on(ig.native_catch_up(&room, true, Duration::ZERO, read(75, None))).unwrap();
        assert_eq!(asked.lock().unwrap().len(), 1);

        // Far more than the cap: the rest is where scrolling up goes on from.
        assert_eq!(ig.store_native_inbox(&page(vec![thread(900, 1)]), true).len(), 1);
        asked.lock().unwrap().clear();
        rt.block_on(ig.native_catch_up(&room, true, Duration::ZERO, read(900, None))).unwrap();
        assert_eq!(asked.lock().unwrap().len(), GAP_PAGES);
        assert_eq!(missing(&ig, &room, 701, 900), 0);
        assert_eq!(ig.inbox.setting(&format!("ig.native_older.{room}")).as_deref(), Some("700"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_dm_is_named_after_its_person_and_a_thread_read_adds_to_it() {
        let (dir, ig) = account("dm", 0);
        let dm = json!({ "thread_id": "77", "users": [{ "pk": "2222", "username": "alice", "full_name": "Alice A", "profile_pic_url": "https://example.invalid/a.jpg" }],
                         "items": [item(1, "2222", 1_765_600_001, json!({ "item_type": "text", "text": "yo" }))], "last_activity_at": 1_765_600_001_000_000_i64 });
        ig.store_native_inbox(&page(vec![dm.clone()]), false);
        let (room, portal, name, is_dm, _) = room_of(&ig);
        assert_eq!((portal.as_str(), name.as_str(), is_dm), ("77|77", "Alice A", true));
        let avatar: String = ig.inbox.db().query_row("SELECT avatar FROM room WHERE room_id=?", [&room], |r| r.get(0)).unwrap();
        assert_eq!(avatar, "https://example.invalid/a.jpg");
        // A thread read: the older page's items join the same chat, in time order.
        let mut t = dm;
        t["items"] = json!([item(1, "2222", 1_765_600_001, json!({ "item_type": "text", "text": "yo" })), item(0, ME, 1_765_600_000, json!({ "item_type": "text", "text": "first" }))]);
        assert_eq!(ig.store_native_thread(&parse_thread(&t).unwrap(), false).as_deref(), Some(room.as_str()));
        let m = messages(&ig, &room);
        assert_eq!(m.iter().map(|(_, c)| c["body"].as_str().unwrap()).collect::<Vec<_>>(), ["first", "yo"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn own_echo_takes_the_pending_message() {
        let (dir, ig) = account("echo", 0);
        let dm = |items: Value| json!({ "thread_id": "77", "users": [{ "pk": "2222", "username": "alice" }], "items": items });
        ig.store_native_inbox(&page(vec![dm(json!([]))]), false);
        let (room, ..) = room_of(&ig);
        let pending = ig.inbox.add_pending(NET, &room, json!({ "msgtype": "m.text", "body": "on my way" }));
        ig.store_native_inbox(&page(vec![dm(json!([item(9, ME, now_ms() / 1000, json!({ "item_type": "text", "text": "on my way" }))]))]), true);
        let m = messages(&ig, &room);
        assert_eq!(m.len(), 1, "no second bubble");
        assert_eq!(ig.inbox.event_of(&room, "9").as_deref(), Some(pending.as_str()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn contents_of_the_apps_items() {
        let c = |v: Value| native_content(&parse_item(&item(1, "2", 1, v)).unwrap());
        assert_eq!(c(json!({ "item_type": "link", "link": { "text": "see https://x.invalid" } })).unwrap()["body"], "see https://x.invalid");
        assert_eq!(c(json!({ "item_type": "text", "text": "" })), None);
        let v = c(json!({ "item_type": "media", "media": { "media_type": 2, "video_versions": [{ "url": "https://example.invalid/v.mp4", "width": 720 }] } })).unwrap();
        assert_eq!((v["msgtype"].as_str(), v["url"].as_str()), (Some("m.video"), Some("https://example.invalid/v.mp4")));
        assert_eq!(c(json!({ "item_type": "media", "media": {} })).unwrap()["body"], "📷 Photo");
        let a = c(json!({ "item_type": "voice_media", "voice_media": { "media": { "audio": { "audio_src": "https://example.invalid/a.m4a", "duration": 3000, "waveform_data": [0.5] } } } })).unwrap();
        assert_eq!((a["msgtype"].as_str(), a["info"]["duration"].as_i64(), a["org.matrix.msc1767.audio"]["waveform"][0].as_i64()), (Some("m.audio"), Some(3000), Some(512)));
        assert_eq!(c(json!({ "item_type": "voice_media" })).unwrap()["body"], "🎤 Voice message");
        // Shared reels and posts: the web client's card, its link the text.
        let reel = c(json!({ "item_type": "clip", "clip": { "clip": { "code": "AbC", "user": { "username": "ann", "profile_pic_url": "https://example.invalid/a.jpg" },
            "caption": { "text": "hello" }, "original_width": 720, "original_height": 1280,
            "image_versions2": { "candidates": [{ "url": "https://example.invalid/c.jpg", "width": 720 }] } } } })).unwrap();
        assert_eq!(reel["body"], "https://www.instagram.com/reel/AbC/");
        let card = &reel[crate::ig::SHARE];
        assert_eq!((card["kind"].as_str(), card["code"].as_str(), card["author"].as_str(), card["caption"].as_str()), (Some("reel"), Some("AbC"), Some("ann"), Some("hello")));
        assert_eq!((card["image"].as_str(), card["w"].as_i64(), card["author_avatar"].as_str()), (Some("https://example.invalid/c.jpg"), Some(720), Some("https://example.invalid/a.jpg")));
        assert_eq!(reel["com.beeper.linkpreviews"][0]["og:url"], "https://www.instagram.com/reel/AbC/");
        let post = c(json!({ "item_type": "media_share", "media_share": { "code": "XyZ", "carousel_media": [{ "image_versions2": { "candidates": [{ "url": "https://example.invalid/1.jpg" }] } }] } })).unwrap();
        assert_eq!((post["body"].as_str(), post[crate::ig::SHARE]["kind"].as_str(), post[crate::ig::SHARE]["image"].as_str()), (Some("https://www.instagram.com/p/XyZ/"), Some("post"), Some("https://example.invalid/1.jpg")));
        // Without a code: the line as before.
        assert_eq!(c(json!({ "item_type": "media_share", "media_share": {} })).unwrap()["body"], "Shared a post");
        assert_eq!(c(json!({ "item_type": "reel_share", "reel_share": { "type": "reply", "text": "nice" } })).unwrap()["body"], "Replied to a story: nice");
        // A mention: the story card the app offers to add to the user's story.
        let m = c(json!({ "item_type": "reel_share", "reel_share": { "type": "mention", "reel_owner_id": 77, "media": { "pk": "3456", "user": { "pk": 77, "username": "ann" },
            "image_versions2": { "candidates": [{ "url": "https://example.invalid/s.jpg" }] } } } })).unwrap();
        let card = &m[crate::ig::SHARE];
        assert_eq!((card["kind"].as_str(), card["code"].as_str(), card["mention"].as_bool()), (Some("story"), Some("3456"), Some(true)));
        assert_eq!(card["url"], "https://www.instagram.com/stories/ann/3456/?reel_id=77");
        assert_eq!(c(json!({ "item_type": "reel_share", "reel_share": { "type": "mention" } })).unwrap()["body"], "Mentioned in a story");
        assert_eq!(c(json!({ "item_type": "raven_media" })).unwrap()["body"], "📷 Disappearing photo or video");
        let log = c(json!({ "item_type": "action_log", "action_log": { "description": "Alice named the group Friends" } })).unwrap();
        assert_eq!((log["msgtype"].as_str(), log["body"].as_str()), (Some("m.notice"), Some("Alice named the group Friends")));
        assert_eq!(c(json!({ "item_type": "action_log", "hide_in_thread": true, "action_log": { "description": "x" } })), None);
        assert_eq!(c(json!({ "item_type": "something_new" })).unwrap()["msgtype"], "m.notice");
        let call = c(json!({ "item_type": "video_call_event", "video_call_event": { "description": "Video chat ended" } })).unwrap();
        assert_eq!((call["msgtype"].as_str(), call["body"].as_str()), (Some("m.notice"), Some("📞 Video chat ended")));
        assert_eq!(c(json!({ "item_type": "video_call_event" })).unwrap()["body"], "📞 Call");
        let x = c(json!({ "item_type": "xma_clip", "xma_clip": [{ "target_url": "https://www.instagram.com/reel/AbC/", "preview_url": "https://example.invalid/p.jpg", "header_title_text": "ann" }] })).unwrap();
        assert_eq!((x["body"].as_str(), x[crate::ig::SHARE]["kind"].as_str(), x[crate::ig::SHARE]["image"].as_str(), x[crate::ig::SHARE]["author"].as_str()),
                   (Some("https://www.instagram.com/reel/AbC/"), Some("reel"), Some("https://example.invalid/p.jpg"), Some("ann")));
        assert_eq!(c(json!({ "item_type": "xma_link", "xma_link": [{ "target_url": "instagram://x" }] })).unwrap()["body"], "🔗 Shared a link");
        assert_eq!(c(json!({ "item_type": "xma_story_share" })).unwrap()["body"], "Shared a story");
        // View-once: watchable once or twice, an ordinary photo when kept in the chat.
        let raven = |mode: &str| json!({ "item_type": "raven_media", "visual_media": { "view_mode": mode,
            "media": { "media_type": 1, "image_versions2": { "candidates": [{ "url": "https://example.invalid/r.jpg", "width": 720 }] } } } });
        let once = c(raven("once")).unwrap();
        assert_eq!((once["msgtype"].as_str(), once["url"].as_str(), once[VIEW_ONCE].as_str()), (Some("m.image"), Some("https://example.invalid/r.jpg"), Some("viewed")));
        assert_eq!(c(raven("replayable")).unwrap()[VIEW_ONCE], "replayed");
        let kept = c(raven("permanent")).unwrap();
        assert_eq!((kept["msgtype"].as_str(), kept.get(VIEW_ONCE)), (Some("m.image"), None));
        assert_eq!(c(json!({ "item_type": "visual_media", "visual_media": { "view_mode": "once", "media": { "media_type": 2 } } })).unwrap()["body"], DISAPPEARING);
    }

    /// A poll as an item may carry it (no reference has its shape: see native/polls.rs).
    fn poll_item(id: u64, ts_s: i64, oui: Value, non: Value) -> Value {
        item(id, "2222", ts_s, json!({ "item_type": "xma_poll", "xma_poll": [{ "poll": { "poll_id": "17", "question_text": "Ce soir ?",
            "options": [{ "option_id": "1", "text": "Oui", "voters": oui }, { "option_id": "2", "text": "Non", "voters": non }] } }] }))
    }

    fn content_of(ig: &Ig, room: &str, remote: &str) -> (Value, i64, i64) {
        let ev = ig.inbox.event_of(room, remote).unwrap();
        let (c, ts, red): (String, i64, i64) = ig.inbox.db().query_row("SELECT content, ts, redacted FROM event WHERE event_id=?", [&ev], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap();
        (serde_json::from_str(&c).unwrap(), ts, red)
    }

    #[test]
    fn a_group_poll_is_a_poll_card_that_follows_the_votes() {
        let (dir, ig) = account("poll", 0);
        let mut items = first_items();
        items.insert(0, poll_item(5, 1_765_600_005, json!([2222]), json!([])));
        items.insert(0, item(6, "3333", 1_765_600_006, json!({ "item_type": "direct_group_poll", "direct_group_poll": { "poll_id": 18 } })));
        ig.store_native_inbox(&page(vec![group(items.clone(), 1_765_600_006, true)]), false);
        let (room, ..) = room_of(&ig);
        let alice = Inbox::user_id(NET, "2222");
        let (c, ts, _) = content_of(&ig, &room, "5");
        let v = crate::polls::view(&c, &[], crate::inbox::ME).unwrap();
        assert_eq!((v["question"].as_str(), v["answers"][0]["voters"].clone(), v["mine"].clone()), (Some("Ce soir ?"), json!([alice]), json!([])));
        assert_eq!(ts, 1_765_600_005_000);
        // A poll whose answers aren't found: a line, which a later read turns into the poll.
        assert_eq!(content_of(&ig, &room, "6").0["body"], "📊 Poll");

        // Read again: the user voted "Non" on the phone. The poll stays where it was: a read
        // doesn't say when the vote came (reported: every poll of a chat came down to now).
        items[1] = poll_item(5, 1_765_600_005, json!([2222]), json!([ME]));
        items[0] = item(6, "3333", 1_765_600_006, json!({ "item_type": "direct_group_poll", "direct_group_poll": { "poll_id": 18, "question": "Où ?", "options": [{ "text": "Ici" }, { "text": "Là" }] } }));
        ig.store_native_inbox(&page(vec![group(items, 1_765_600_006, true)]), true);
        let (c, ts, _) = content_of(&ig, &room, "5");
        let v = crate::polls::view(&c, &[], crate::inbox::ME).unwrap();
        assert_eq!((v["answers"][1]["voters"].clone(), v["mine"].clone(), v["total"].as_i64()), (json!([crate::inbox::ME]), json!(["1"]), Some(2)));
        assert_eq!(ts, 1_765_600_005_000, "not moved by a read");
        assert_eq!(content_of(&ig, &room, "6").0["org.matrix.msc3381.poll.start"]["question"]["org.matrix.msc1767.text"], "Où ?");
        // The latest page without it (it is older): not unsent.
        ig.store_native_thread(&parse_thread(&group(first_items(), 1_765_600_006, true)).unwrap(), true);
        assert_eq!(content_of(&ig, &room, "5").2, 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The app's group poll item as read live (`direct_group_poll_v1`): the poll as it was
    /// when the item was added, and a line saying who did what.
    fn list_poll_item(id: u64, user: &str, ts_s: i64, line: &str, oui: Value, non: Value) -> Value {
        let n = |v: &Value| v.as_array().map_or(0, Vec::len);
        item(id, user, ts_s, json!({ "item_type": "direct_group_poll_v1", "direct_group_poll_v1": [{
            "action_log": { "description": line }, "list_items_id": 17977576794197811_u64, "list_items_description_text": "Ce soir ?",
            "list_item_id_1": 1, "list_item_title_text_1": "Oui", "list_item_total_votes_count_1": n(&oui), "list_item_voter_igids_1": oui,
            "list_item_id_2": 2, "list_item_title_text_2": "Non", "list_item_total_votes_count_2": n(&non), "list_item_voter_igids_2": non,
            "poll_config": { "allow_multiple": false, "allow_revote": true }, "version": 2 }] }))
    }

    #[test]
    fn the_apps_group_poll_is_one_card_its_votes_lines() {
        let (dir, ig) = account("listpoll", 0);
        let mut items = first_items();
        items.insert(0, list_poll_item(5, "2222", 1_765_600_005, "Alice created a poll", json!([]), json!([])));
        items.insert(0, list_poll_item(6, "3333", 1_765_600_006, "Bob voted Oui", json!(["3333"]), json!([])));
        ig.store_native_inbox(&page(vec![group(items.clone(), 1_765_600_006, true)]), false);
        let (room, ..) = room_of(&ig);
        let bob = Inbox::user_id(NET, "3333");
        let v = crate::polls::view(&content_of(&ig, &room, "5").0, &[], crate::inbox::ME).unwrap();
        assert_eq!((v["question"].as_str(), v["answers"][0]["voters"].clone(), v["total"].as_i64()), (Some("Ce soir ?"), json!([bob.clone()]), Some(1)));
        let line = content_of(&ig, &room, "6").0;
        assert_eq!((line["msgtype"].as_str(), line["body"].as_str()), (Some("m.notice"), Some("Bob voted Oui")));

        // Read again, the card's own (older) state doesn't take back Bob's vote; a new vote
        // (the user, "Non") brings it up to date.
        items.insert(0, list_poll_item(7, ME, 1_765_600_007, "You voted Non", json!(["3333"]), json!([ME])));
        ig.store_native_inbox(&page(vec![group(items.clone(), 1_765_600_007, true)]), true);
        let v = crate::polls::view(&content_of(&ig, &room, "5").0, &[], crate::inbox::ME).unwrap();
        assert_eq!((v["answers"][0]["voters"].clone(), v["mine"].clone(), v["total"].as_i64()), (json!([bob]), json!(["1"]), Some(2)));
        assert_eq!(content_of(&ig, &room, "7").0["msgtype"], "m.notice");

        // A later item lists "Non" first (Instagram reorders the answers as votes come): the
        // card keeps its order, each answer its own votes.
        let mut swapped = list_poll_item(8, "3333", 1_765_600_008, "Bob voted Non", json!([]), json!(["3333", ME]));
        let p = swapped["direct_group_poll_v1"][0].as_object_mut().unwrap();
        for k in ["id", "title_text", "total_votes_count", "voter_igids"] {
            let (a, b) = (format!("list_item_{k}_1"), format!("list_item_{k}_2"));
            let (va, vb) = (p[&a].clone(), p[&b].clone());
            p.insert(a, vb);
            p.insert(b, va);
        }
        items.insert(0, swapped);
        ig.store_native_inbox(&page(vec![group(items, 1_765_600_008, true)]), true);
        let v = crate::polls::view(&content_of(&ig, &room, "5").0, &[], crate::inbox::ME).unwrap();
        let bob = Inbox::user_id(NET, "3333");
        assert_eq!((v["answers"][0]["text"].as_str(), v["answers"][1]["text"].as_str()), (Some("Oui"), Some("Non")));
        assert_eq!((v["answers"][0]["count"].as_i64(), v["answers"][1]["count"].as_i64(), v["mine"].clone()), (Some(0), Some(2), json!(["1"])));
        assert_eq!(v["answers"][1]["voters"], json!([bob, crate::inbox::ME]));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Reported: a notification for every vote in a group's poll.
    #[test]
    fn a_vote_never_notifies_a_new_poll_does() {
        struct Heard(std::sync::Mutex<Vec<String>>);
        impl crate::inbox::ChangeListener for Heard {
            fn on_change(&self, json: String) {
                if json.contains("\"notify\"") {
                    self.0.lock().unwrap().push(json);
                }
            }
        }
        let (dir, _) = account("pollquiet", 0);
        let heard = Arc::new(Heard(Default::default()));
        let sub = dir.join("2");
        std::fs::create_dir_all(&sub).unwrap();
        let ig = Ig::new(Arc::new(Inbox::open(&sub, heard.clone()).unwrap()), 0);
        ig.inbox.set_setting(&ig.skey("user_id"), ME);
        ig.set_native_mode(true);
        let loud = |items: Vec<Value>, ts: i64| {
            let mut g = group(items, ts, true);
            g["muted"] = json!(false);
            page(vec![g])
        };
        let mut items = first_items();
        ig.store_native_inbox(&loud(items.clone(), 1_765_600_004), false);
        let (room, ..) = room_of(&ig);
        let state = || (heard.0.lock().unwrap().len(), ig.inbox.db().query_row("SELECT unread FROM room WHERE room_id=?", [&room], |r| r.get::<_, i64>(0)).unwrap());
        let (n0, u0) = state();
        let mut live = |it: Value, ts: i64| {
            items.insert(0, it);
            ig.store_native_inbox(&loud(items.clone(), ts), true);
        };
        live(list_poll_item(1005, "2222", 1_765_600_105, "Alice created a poll", json!([]), json!([])), 1_765_600_105);
        assert_eq!(state(), (n0 + 1, u0 + 1), "a new poll is told once");
        live(list_poll_item(1006, "3333", 1_765_600_106, "Bob voted Oui", json!(["3333"]), json!([])), 1_765_600_106);
        live(list_poll_item(1007, "2222", 1_765_600_107, "Alice voted Non", json!(["3333"]), json!(["2222"])), 1_765_600_107);
        // A poll made before what is kept here, first read through a vote.
        let mut old = list_poll_item(1008, "3333", 1_765_600_108, "Bob voted Oui", json!(["3333"]), json!([]));
        old["direct_group_poll_v1"][0]["list_items_id"] = json!(99);
        live(old, 1_765_600_108);
        assert_eq!(state(), (n0 + 1, u0 + 1), "votes: no notification, not unread");
        let v = crate::polls::view(&content_of(&ig, &room, "1005").0, &[], crate::inbox::ME).unwrap();
        assert_eq!(v["total"].as_i64(), Some(2), "the votes are counted");
        // A message after them is told as before.
        live(item(1009, "2222", 1_765_600_109, json!({ "item_type": "text", "text": "hi" })), 1_765_600_109);
        assert_eq!(state(), (n0 + 2, u0 + 2));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn view_once_media_is_kept_as_view_once() {
        let (dir, ig) = account("raven", 0);
        let raven = |id: u64, user: &str, mode: &str, seen: Value, media: bool| {
            let mut vm = json!({ "view_mode": mode, "seen_user_ids": seen });
            if media {
                vm["media"] = json!({ "media_type": 2, "video_versions": [{ "url": format!("https://example.invalid/{id}.mp4"), "width": 720 }] });
            }
            item(id, user, 1_765_600_000 + id as i64, json!({ "item_type": "raven_media", "visual_media": vm }))
        };
        let t = |id: u64| item(id, "2222", 1_765_600_000 + id as i64, json!({ "item_type": "text", "text": format!("m{id}") }));
        let dm = |items: Vec<Value>| json!({ "thread_id": "77", "users": [{ "pk": "2222", "username": "alice" }], "items": items, "has_older": true, "oldest_cursor": "1" });
        let first = vec![t(26), raven(24, "2222", "once", json!([]), false), raven(23, "2222", "replayable", json!([ME]), true), raven(22, ME, "once", json!([]), true), raven(21, "2222", "once", json!([]), true), t(20)];
        ig.store_native_thread(&parse_thread(&dm(first)).unwrap(), false);
        let (room, ..) = room_of(&ig);
        let vo = |id: &str| content_of(&ig, &room, id).0[VIEW_ONCE].as_str().map(str::to_string);
        let c21 = content_of(&ig, &room, "21").0;
        assert_eq!((c21["msgtype"].as_str(), c21["url"].as_str(), vo("21").as_deref()), (Some("m.video"), Some("https://example.invalid/21.mp4"), Some("viewed")));
        assert_eq!(vo("22").as_deref(), Some("sent"), "the user's own");
        assert_eq!(vo("23").as_deref(), Some("viewed"), "seen once elsewhere: its replay is left");
        assert_eq!(content_of(&ig, &room, "24").0["body"], DISAPPEARING);
        // Read again: 21 seen on the phone (left out of the item), 24's video given now.
        let again = vec![t(26), raven(24, "2222", "once", json!([]), true), raven(23, "2222", "replayable", json!([ME]), true), raven(22, ME, "once", json!([2222]), true), raven(21, "2222", "once", json!([ME]), false), t(20)];
        ig.store_native_thread(&parse_thread(&dm(again)).unwrap(), true);
        assert_eq!(vo("21").as_deref(), Some("opened"));
        assert_eq!(content_of(&ig, &room, "21").0["url"], "https://example.invalid/21.mp4", "kept for ghost mode");
        assert_eq!((vo("22").as_deref(), vo("23").as_deref(), vo("24").as_deref()), (Some("sent"), Some("viewed"), Some("viewed")));
        assert_eq!(content_of(&ig, &room, "23").0[REPLAY_LEFT], true);
        // Realtime can add the media after an initial placeholder, refresh a URL
        // and acknowledge our first watch. An older patch must not revive item 21.
        let live = |v: Value| ig.native_live_item(&room, &parse_item(&v).unwrap());
        live(raven(21, "2222", "once", json!([]), true));
        assert_eq!(vo("21").as_deref(), Some("opened"));
        live(raven(27, "2222", "replayable", json!([]), false));
        live(raven(27, "2222", "replayable", json!([]), true));
        assert_eq!(vo("27").as_deref(), Some("replayed"));
        live(raven(27, "2222", "replayable", json!([]), false));
        assert_eq!(vo("27").as_deref(), Some("replayed"));
        let ev = ig.inbox.event_of(&room, "27").unwrap();
        ig.inbox.set_setting(&format!("vo:{ev}"), "1");
        let mut echo = raven(27, "2222", "replayable", json!([ME]), true);
        echo["visual_media"]["media"]["video_versions"][0]["url"] = json!("https://example.invalid/new.mp4");
        live(echo);
        assert_eq!(vo("27").as_deref(), Some("replayed"));
        assert_eq!(content_of(&ig, &room, "27").0["url"], "https://example.invalid/new.mp4");
        // The app leaves them out of a page once seen: not unsent.
        ig.store_native_thread(&parse_thread(&dm(vec![t(26), t(20)])).unwrap(), true);
        for id in ["21", "22", "23", "24"] {
            assert_eq!(content_of(&ig, &room, id).2, 0, "{id}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn polls_and_story_polls_go_the_apps_way() {
        let (dir, ig) = account("pollroute", 0);
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let portal = format!("17890000000000001|{TID}");
        // A vote and a new poll go on the app's calls (offline here: said so, never sent on the
        // web).
        assert_eq!(rt.block_on(ig.vote_poll("!r", &portal, "$e", &["0".into()])).unwrap_err().to_string(), "Instagram is not connected");
        assert_eq!(rt.block_on(ig.create_poll(&portal, &crate::polls::NewPoll::default())).unwrap_err().to_string(), "Instagram is not connected");
        let mut caps = crate::polls::caps(NET);
        ig.poll_caps(&mut caps);
        assert_eq!((caps["vote"].as_bool(), caps["change"].as_bool(), caps["retract"].as_bool(), caps["create"].as_bool()), (Some(true), Some(true), Some(true), Some(true)));
        assert_eq!((caps["multiple"].as_bool(), caps["multiple_only"].as_bool(), caps["voters"].as_bool()), (Some(true), Some(true), Some(true)));
        assert_eq!(rt.block_on(ig.story_poll_vote("1_2", "3", 0)).unwrap_err().to_string(), "Instagram is not connected");
        assert_eq!(rt.block_on(ig.story_poll_voters("1_2", "3")).unwrap_err().to_string(), "Instagram is not connected");
        // Bad ids are refused before any request.
        connect_offline(&ig);
        assert!(rt.block_on(ig.story_poll_vote("1/x", "3", 0)).unwrap_err().to_string().contains("not a valid"));
        assert!(rt.block_on(ig.story_poll_voters("1", "3?")).unwrap_err().to_string().contains("not a valid"));
        // A web login: its own caps, no voters call.
        ig.set_native_mode(false);
        let mut web = crate::polls::caps(NET);
        ig.poll_caps(&mut web);
        assert_eq!(web, crate::polls::caps(NET));
        assert!(matches!(rt.block_on(ig.story_poll_voters("1", "3")), Err(EngineError::NotYet(_))));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn refused_sessions_are_told_apart() {
        assert!(is_auth_failure("Instagram direct_v2/inbox/: login_required (HTTP 403)"));
        assert!(is_auth_failure("Instagram direct_v2/inbox/: HTTP 401"));
        assert!(is_auth_failure("Instagram x: challenge_required (HTTP 400)"));
        assert!(!is_auth_failure("Instagram direct_v2/inbox/: Please wait a few minutes (HTTP 429)"));
        assert!(!is_auth_failure("error sending request"));
    }

    #[test]
    fn the_mode_pairs_and_goes_with_logout() {
        for slot in [0, 2] {
            let (dir, ig) = account(&format!("mode{slot}"), slot);
            assert!(ig.native_mode());
            assert!(!ig.paired(), "no token yet");
            ig.inbox.set_setting(&ig.skey("native.token"), "Bearer IGT:2:e30=");
            ig.inbox.set_setting(&ig.skey("native.device"), "{\"phone\":1}");
            assert!(ig.paired());
            assert_eq!(ig.bridge_state(), "CONNECTING");
            ig.logout();
            assert!(!ig.native_mode() && !ig.paired());
            assert_eq!(ig.inbox.setting(&ig.skey("native.token")), None);
            assert_eq!(ig.inbox.setting(&ig.skey("native.device")).as_deref(), Some("{\"phone\":1}"), "the phone stays with the slot");
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn the_next_account_never_calls_under_the_last_ones_id() {
        for slot in [0, 2] {
            let (dir, ig) = account(&format!("ownid{slot}"), slot);
            let is = |pk: &str| ig.inbox.set_setting(&ig.skey("user_id"), pk);
            is("111");
            ig.keep_own_id("native.fbid", "17840000000000111");
            ig.keep_own_id("fbid_v2", "17841000000000111");
            assert_eq!(ig.own_id_kept("native.fbid").as_deref(), Some("17840000000000111"));
            // Another account logged in over it: the ID is asked again.
            is("222");
            assert_eq!(ig.own_id_kept("native.fbid"), None);
            assert_eq!(ig.own_id_kept("fbid_v2"), None);
            // Kept by an older version, without its account: not trusted.
            ig.inbox.set_setting(&ig.skey("native.fbid"), "17840000000000111");
            assert_eq!(ig.own_id_kept("native.fbid"), None);
            ig.logout();
            assert_eq!(ig.inbox.setting(&ig.skey("native.fbid")), None);
            assert_eq!(ig.inbox.setting(&ig.skey("fbid_v2")), None);
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn a_refused_session_asks_to_log_in_again() {
        let (dir, ig) = account("refused", 0);
        ig.inbox.set_setting(&ig.skey("native.token"), "Bearer IGT:2:e30=");
        ig.native_refused("login_required (HTTP 403)");
        assert!(!ig.paired());
        assert_eq!(ig.bridge_state(), "BAD_CREDENTIALS");
        assert!(ig.lock().stopped);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn web_actions_are_refused_with_the_app_login() {
        let (dir, ig) = account("refuse", 0);
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let portal = format!("17890000000000001|{TID}");
        for e in [
            rt.block_on(ig.send_media(&portal, vec![1], "a.pdf", "application/pdf", false)).unwrap_err(),
            rt.block_on(ig.search("alice")).map(|_| ()).unwrap_err(),
            rt.block_on(ig.post_story(vec![1], 1, 1)).map(|_| ()).unwrap_err(),
        ] {
            assert_eq!(e.to_string(), NATIVE_ONLY);
        }
        // Not connected yet: a text waits for the connection (the engine tries it again);
        // reactions and unsends go to the app's API too.
        assert_eq!(rt.block_on(ig.send_text(&portal, "hi", None)).unwrap_err().to_string(), "Instagram is not connected");
        assert_eq!(rt.block_on(ig.react(&portal, "1", "👍", "")).unwrap_err().to_string(), "Instagram is not connected");
        assert_eq!(rt.block_on(ig.unsend(&portal, "1")).unwrap_err().to_string(), "Instagram is not connected");
        assert_eq!(rt.block_on(ig.edit(&portal, "1", "x")).unwrap_err().to_string(), "Instagram is not connected");
        assert_eq!(rt.block_on(ig.send_media(&portal, vec![1], "a.jpg", "image/jpeg", false)).unwrap_err().to_string(), "Instagram is not connected");
        // A web login turns the mode off; the web client is told it isn't connected, as before.
        ig.set_native_mode(false);
        assert_eq!(rt.block_on(ig.edit(&portal, "1", "x")).unwrap_err().to_string(), "Instagram is not connected");
        assert_eq!(rt.block_on(ig.send_media(&portal, vec![1], "a.pdf", "application/pdf", false)).unwrap_err().to_string(), "Instagram is not connected");
        ig.inbox.set_setting(&ig.skey("cookies"), "sessionid=1; ds_user_id=1111");
        assert!(ig.paired());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Connected to the app's API without any request made (the tests' calls fail before one).
    fn connect_offline(ig: &Ig) {
        ig.lock().native = Some(Arc::new(Native::new(ig.inbox.clone(), ig.slot).unwrap()));
    }

    #[test]
    fn reactions_unsends_and_edits_go_to_the_apps_api() {
        let (dir, ig) = account("route", 0);
        connect_offline(&ig);
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let portal = format!("17890000000000001|{TID}");
        // A web message id is refused before any request: proof the call went the app's way.
        for e in [
            rt.block_on(ig.react(&portal, "mid.$x", "👍", "")).unwrap_err(),
            rt.block_on(ig.unsend(&portal, "mid.$x")).unwrap_err(),
            rt.block_on(ig.edit(&portal, "mid.$x", "x")).unwrap_err(),
        ] {
            assert!(e.to_string().contains("not a valid id"), "{e}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn media_goes_to_the_apps_api_by_kind() {
        let (dir, ig) = account("media", 0);
        connect_offline(&ig);
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        // A chat without the app's thread id is refused before any upload: proof the photo,
        // the video and the voice message went the app's way.
        let portal = "17890000000000001|mid.x";
        for (name, mime, voice) in [("a.jpg", "image/jpeg", false), ("a.png", "image/png", false), ("a.mp4", "video/mp4", false), ("v.m4a", "audio/mp4", true)] {
            let e = rt.block_on(ig.send_media(portal, vec![1], name, mime, voice)).unwrap_err();
            assert!(e.to_string().contains("not a valid id"), "{name}: {e}");
        }
        // Other files, and a voice message Instagram wouldn't take, say so without a request.
        for (name, mime, voice) in [("a.pdf", "application/pdf", false), ("a.gif", "image/gif", false), ("a.mp3", "audio/mpeg", false)] {
            assert_eq!(rt.block_on(ig.send_media(portal, vec![1], name, mime, voice)).unwrap_err().to_string(), NATIVE_ONLY, "{name}");
        }
        assert!(rt.block_on(ig.send_media(portal, vec![1], "v.ogg", "audio/ogg; codecs=opus", true)).unwrap_err().to_string().contains("AAC"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The reactions on a room's message: (sender, key), by sender.
    fn reactions(ig: &Ig, room: &str, remote: &str) -> Vec<(String, String)> {
        let ev = ig.inbox.event_of(room, remote).unwrap();
        let db = ig.inbox.db();
        let mut st = db.prepare("SELECT sender, key FROM reaction WHERE target=? ORDER BY sender").unwrap();
        st.query_map([&ev], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().flatten().collect()
    }

    #[test]
    fn reactions_follow_the_items_list() {
        let (dir, ig) = account("react", 0);
        let mut items = first_items();
        items[1]["reactions"] = json!({ "emojis": [
            { "sender_id": 2222, "emoji": "😂", "timestamp": 1_765_600_005_000_000_i64 },
            { "sender_id": ME, "emoji": "👍", "timestamp": 1_765_600_006_000_000_i64 }
        ] });
        items[3]["reactions"] = json!({ "likes": [{ "sender_id": "3333", "timestamp": 1_765_600_007_000_000_i64 }], "likes_count": 1 });
        ig.store_native_inbox(&page(vec![group(items, 1_765_600_004, true)]), false);
        let (room, ..) = room_of(&ig);
        let alice = Inbox::user_id(NET, "2222");
        let bob = Inbox::user_id(NET, "3333");
        let mut want = vec![(alice.clone(), "😂".to_string()), (crate::inbox::ME.to_string(), "👍".to_string())];
        want.sort();
        assert_eq!(reactions(&ig, &room, "3"), want, "mine by the session's pk");
        assert_eq!(reactions(&ig, &room, "1"), vec![(bob, "❤️".to_string())], "the old heart");
        // Next read: Alice changed hers, mine and Bob's were taken back (his field gone).
        let mut items = first_items();
        items[1]["reactions"] = json!({ "emojis": [{ "sender_id": 2222, "emoji": "🔥", "timestamp": 1_765_600_008_000_000_i64 }] });
        ig.store_native_inbox(&page(vec![group(items, 1_765_600_004, true)]), true);
        assert_eq!(reactions(&ig, &room, "3"), vec![(alice, "🔥".to_string())]);
        assert!(reactions(&ig, &room, "1").is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_edited_text_takes_its_new_words() {
        let (dir, ig) = account("edit", 0);
        ig.store_native_inbox(&page(vec![group(first_items(), 1_765_600_004, true)]), false);
        let (room, ..) = room_of(&ig);
        let mut items = first_items();
        items[1]["text"] = json!("hi Alice!");
        items[3]["text"] = json!("hello there");
        ig.store_native_inbox(&page(vec![group(items, 1_765_600_004, true)]), true);
        let m = messages(&ig, &room);
        assert_eq!((m[0].1["body"].as_str(), m[2].1["body"].as_str()), (Some("hello there"), Some("hi Alice!")));
        // The reply stays a reply.
        assert_eq!(m[2].1["m.relates_to"]["m.in_reply_to"]["event_id"].as_str(), ig.inbox.event_of(&room, "1").as_deref());
        let edited: i64 = ig.inbox.db().query_row("SELECT count(*) FROM event WHERE room_id=? AND edited_ts IS NOT NULL AND edited_ts>0", [&room], |r| r.get(0)).unwrap();
        assert_eq!(edited, 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unsent_items_go_and_web_ids_stay() {
        let (dir, ig) = account("unsend", 0);
        let dm = |items: Vec<Value>| json!({ "thread_id": "77", "users": [{ "pk": "2222", "username": "alice" }], "items": items, "has_older": true, "oldest_cursor": "1" });
        let t = |id: u64, ts: i64| item(id, "2222", ts, json!({ "item_type": "text", "text": format!("m{id}") }));
        ig.store_native_thread(&parse_thread(&dm(vec![t(13, 1_765_600_013), t(12, 1_765_600_012), t(11, 1_765_600_011), t(10, 1_765_600_010)])).unwrap(), false);
        let (room, ..) = room_of(&ig);
        // A message kept from a web login within the same span, and one still sending.
        ig.inbox.add_message(NET, NewMessage { room: &room, remote_id: "mid.$abc", remote_sender: "2222", mine: false, ts: 1_765_600_011_500, content: text("web"), status: "sent", live: false });
        let pending = ig.inbox.add_pending(NET, &room, text("sending"));
        let redacted = |id: &str| -> i64 {
            let ev = ig.inbox.event_of(&room, id).unwrap();
            ig.inbox.db().query_row("SELECT redacted FROM event WHERE event_id=?", [&ev], |r| r.get(0)).unwrap()
        };
        // An older page (scrolled up) without 11, between two known items: 11 was unsent.
        ig.add_native_items(&room, &parse_thread(&dm(vec![t(12, 1_765_600_012), t(10, 1_765_600_010)])).unwrap().items, false, false);
        assert_eq!((redacted("10"), redacted("11"), redacted("12"), redacted("13")), (0, 1, 0, 0), "13 is past an older page's span");
        assert_eq!(redacted("mid.$abc"), 0);
        // The latest page covers what came after its newest item: 13 unsent as the last one.
        ig.store_native_thread(&parse_thread(&dm(vec![t(12, 1_765_600_012), t(10, 1_765_600_010)])).unwrap(), true);
        assert_eq!(redacted("13"), 1);
        assert_eq!(redacted("mid.$abc"), 0);
        let still: i64 = ig.inbox.db().query_row("SELECT count(*) FROM event WHERE event_id=? AND redacted=0", [&pending], |r| r.get(0)).unwrap();
        assert_eq!(still, 1, "a message still sending stays");
        // Not the last half minute: an item just stored that the page doesn't hold yet stays.
        let now_s = now_ms() / 1000;
        ig.store_native_thread(&parse_thread(&dm(vec![t(14, now_s), t(12, 1_765_600_012)])).unwrap(), true);
        ig.store_native_thread(&parse_thread(&dm(vec![t(12, 1_765_600_012), t(10, 1_765_600_010)])).unwrap(), true);
        assert_eq!(redacted("14"), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An inbox page of one chat (`k`), with the cursor of the next page when there is one.
    fn older_page(k: u64, next: Option<&str>) -> NInbox {
        let t = json!({ "thread_id": format!("{}", 500 + k), "users": [{ "pk": format!("{}", 9000 + k), "username": format!("u{k}") }],
                        "items": [item(k, &format!("{}", 9000 + k), 1_765_000_000 + k as i64, json!({ "item_type": "text", "text": "old" }))],
                        "last_activity_at": (1_765_000_000 + k as i64) * 1_000_000 });
        parse_inbox(&json!({ "inbox": { "threads": [t], "has_older": next.is_some(), "oldest_cursor": next.unwrap_or("") } }))
    }

    fn older_state(ig: &Ig) -> Value {
        serde_json::from_str(&ig.inbox.setting(&ig.skey("native.older_inbox")).unwrap()).unwrap()
    }

    #[test]
    fn older_inbox_pages_once_a_day_up_to_the_cap() {
        let (dir, ig) = account("older", 2);
        connect_offline(&ig);
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let asked: Arc<Mutex<Vec<String>>> = Arc::default();
        let fetch = |last: u64, fail_at: Option<u64>| {
            let asked = asked.clone();
            move |c: String| {
                asked.lock().unwrap().push(c.clone());
                let k: u64 = c.trim_start_matches('c').parse().unwrap();
                async move {
                    if Some(k) == fail_at {
                        return Err(err("HTTP 500"));
                    }
                    let next = format!("c{}", k + 1);
                    Ok(older_page(k, (k < last).then_some(next.as_str())))
                }
            }
        };
        let rooms = |ig: &Ig| -> i64 { ig.inbox.db().query_row("SELECT count(*) FROM room WHERE network=?", [NET], |r| r.get(0)).unwrap() };
        // To the last page: three pages, their chats as history, the day's run noted.
        rt.block_on(ig.native_older_inbox(Some("c1".into()), Duration::ZERO, fetch(3, None)));
        assert_eq!(*asked.lock().unwrap(), ["c1", "c2", "c3"]);
        assert_eq!(rooms(&ig), 3);
        let unread: i64 = ig.inbox.db().query_row("SELECT sum(unread) FROM room WHERE network=?", [NET], |r| r.get(0)).unwrap();
        assert_eq!(unread, 0);
        let st = older_state(&ig);
        assert_eq!((st["user"].as_str(), st["cursor"].as_str()), (Some(ME), Some("")));
        assert!(now_ms() - st["at"].as_i64().unwrap() < 60_000);
        // Again the same day: nothing read.
        rt.block_on(ig.native_older_inbox(Some("c1".into()), Duration::ZERO, fetch(3, None)));
        assert_eq!(asked.lock().unwrap().len(), 3);
        // A day later, endless pages: stops at the cap.
        ig.inbox.set_setting(&ig.skey("native.older_inbox"), &json!({ "user": ME, "at": now_ms() - DAY_MS - 1, "cursor": "" }).to_string());
        asked.lock().unwrap().clear();
        rt.block_on(ig.native_older_inbox(Some("c1".into()), Duration::ZERO, fetch(u64::MAX, None)));
        assert_eq!(asked.lock().unwrap().len(), OLDER_INBOX_PAGES);
        assert_eq!(older_state(&ig)["cursor"], format!("c{}", OLDER_INBOX_PAGES + 1), "the rest another day");
        // A run cut short goes on from its page; a page failing twice in a row starts over.
        ig.inbox.set_setting(&ig.skey("native.older_inbox"), &json!({ "user": ME, "at": 0, "cursor": "c40" }).to_string());
        asked.lock().unwrap().clear();
        rt.block_on(ig.native_older_inbox(Some("c1".into()), Duration::ZERO, fetch(100, Some(41))));
        assert_eq!(*asked.lock().unwrap(), ["c40", "c41"]);
        assert_eq!((older_state(&ig)["cursor"].as_str(), older_state(&ig)["at"].as_i64()), (Some("c41"), Some(0)));
        asked.lock().unwrap().clear();
        rt.block_on(ig.native_older_inbox(Some("c1".into()), Duration::ZERO, fetch(100, Some(41))));
        assert_eq!(*asked.lock().unwrap(), ["c41"]);
        assert_eq!(older_state(&ig)["cursor"], "");
        // Disconnected: nothing read, where it stopped kept.
        ig.inbox.set_setting(&ig.skey("native.older_inbox"), &json!({ "user": ME, "at": 0, "cursor": "c50" }).to_string());
        ig.lock().native = None;
        asked.lock().unwrap().clear();
        rt.block_on(ig.native_older_inbox(Some("c1".into()), Duration::ZERO, fetch(100, None)));
        assert!(asked.lock().unwrap().is_empty());
        assert_eq!(older_state(&ig)["cursor"], "c50");
        // Another account's run is not taken for this one's.
        connect_offline(&ig);
        ig.inbox.set_setting(&ig.skey("native.older_inbox"), &json!({ "user": "9", "at": now_ms(), "cursor": "c60" }).to_string());
        rt.block_on(ig.native_older_inbox(None, Duration::ZERO, fetch(100, None)));
        assert!(asked.lock().unwrap().is_empty());
        assert_eq!(older_state(&ig)["user"], ME);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
