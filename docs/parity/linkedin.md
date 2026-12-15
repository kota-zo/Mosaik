# LinkedIn: parity with mautrix-linkedin

Reference: `ref/mautrix-linkedin` at `origin/HEAD` (December 2026: 3a6f0d8, b822f5e, cb3775d,
4024644, 8256cb9 reviewed). Our code: `rust/omnicore/src/linkedin.rs`, `src/linkedin/`,
`src/engine_li.rs` (and the LinkedIn branches of `engine.rs`, `engine_wa.rs`, `engine_send.rs`).

State: **present** (was already there), **done** (this session), **left**, **impossible**.

## Latest bridge commits

| Commit | Mosaik |
|---|---|
| 8256cb9 linkedingo: retry throttled conversation deletes | done: `linkedin.rs::delete_conversation` + `linkedin/api.rs::delete_retry_wait` (429/500/502-504/network, 5 retries, 2 s doubling) |
| 4024644 dbmeta: keep sync state when logging in again | done: `engine_li.rs::li_login_again`, `linkedin.rs::adopt_session` (re-login of the same account renews cookies/track/page/browser, keeps `sync`/`walked`); `connect` resets them when another account takes the slot |
| cb3775d login: in-app approval sent as an SDUI screen | already fine: our login is linkedin.com's own page in the web view (no password client); LinkedIn's page runs the app approval itself and we wait for the feed URL |
| b822f5e chatinfo: reset events_default | not relevant: Matrix power levels of rooms the legacy bridge made read-only; Mosaik has no Matrix rooms |
| 3a6f0d8 capabilities: build room features after ffmpeg path | not relevant: init order of Matrix room features (we send AAC voice notes directly, no ffmpeg) |

## Inventory

| Function | Bridge (file) | Mosaik (file::function) | State | Note |
|---|---|---|---|---|
| Login with cookies | connector/login.go CookieLogin | engine_li.rs::li_login_step, li_connect_login | present | LinkedIn's page in the web view, cookies + X-LI-Track captured |
| Login with password (SDUI, checkpoints, PIN, app approval) | linkedingo/login*.go, connector/login_password.go | engine_li.rs::li_login_step | present | the web view page does password, 2FA, checkpoints and in-app approval itself |
| Re-login keeps sync state | connector/dbmeta.go CopyFrom | engine_li.rs::li_login_again, linkedin.rs::adopt_session | done | |
| Who am I | linkedingo/self.go GetCurrentUserProfile | linkedin.rs::whoami | present | |
| Logout | linkedingo/self.go Logout, client.go LogoutRemote | linkedin.rs::logout | present | |
| Session errors (bad credentials / transient) | connector/handlelinkedin.go, errors.go | linkedin/api.rs::classify, linkedin.rs::ended, bridge_state | present | |
| Realtime SSE + heartbeat + reconnect | linkedingo/realtime.go | linkedin.rs::realtime, stream_once, heartbeat | present | |
| Inbox walk (cursor pages) | connector/chatsync.go, conversations.go GetConversationsPage | linkedin.rs::walk | present | |
| Sync by token (+ deleted URNs) | chatsync.go getConversationsBySyncToken | linkedin.rs::sync, catch_up | present | bad token: walk again |
| Conversation deleted elsewhere | handlelinkedin.go onRealtimeConversationDelete | linkedin.rs::conversation_deleted | present | |
| Chat info: name, DM/group, avatar, members | connector/chatinfo.go conversationToChatInfo | linkedin.rs::apply_conversation | present | |
| Group members follow the full list (removed ones leave) | chatinfo.go (IsFull member list) | linkedin.rs::sync_members | done | |
| Message requests (pending, connection status, accept by replying) | chatinfo.go needsAccept/connectionStatus, handlematrix.go | linkedin.rs::apply_conversation, create_message (conversationState ACCEPTED) | present | |
| Decline request / delete chat | handlematrix.go HandleMatrixDeleteChat | engine_li.rs::li_delete_chat, linkedin.rs::delete_conversation | present | throttle retry done |
| Disabled features (reactions, edit, delete, reply, voice) | capabilities.go | linkedin.rs::room_caps | present | |
| Disabled features: add participant, rename | capabilities.go | linkedin.rs::room_caps | done | REMOVE_PARTICIPANT not separate (one "members" cap here) |
| Pinned (STARRED) / archive / mute | handlematrix.go HandleRoomTag, HandleMute | linkedin.rs::set_category, set_muted, engine_tg.rs push_state, engine_li.rs::li_push_mute | present | |
| Mark read / unread | handlematrix.go HandleMatrixReadReceipt, HandleMarkedUnread | linkedin.rs::mark_read, engine_li.rs::li_push_unread | present | |
| Read receipts of others, own read elsewhere | handlelinkedin.go onRealtimeMessageSeenReceipts | linkedin.rs::on_update (Seen) | present | |
| Typing in / out | handlelinkedin.go onRealtimeTypingIndicator, typing.go | linkedin.rs::on_update (Typing), typing | present | |
| Delivery acknowledgement | handlelinkedin.go acknowledgeDelivery | linkedin.rs::ack | present | |
| Send text, mentions | handlematrix.go HandleMatrixMessage, matrixfmt | linkedin.rs::send_text, mention_spans | present | |
| Emote (/me) | handlematrix.go | - | impossible | Matrix m.emote; the app has no emote message |
| Replies | handlematrix.go (repliedMessageContent) | linkedin.rs::reply_union | present | |
| Photos, files | handlematrix.go, media.go UploadMedia | linkedin.rs::send_media, upload | present | |
| Voice notes (AAC) | handlematrix.go (audio, ffmpeg for ogg) | linkedin.rs::send_media | present | the app records AAC, no conversion needed |
| Videos as video attachment | handlematrix.go (MESSAGING_VIDEO_ATTACHMENT) | linkedin.rs::send_media, video_union | done | were sent as files |
| Edit / recall | handlematrix.go HandleMatrixEdit, HandleMatrixMessageRemove | linkedin.rs::edit, recall | present | bridge's 60 min limit not enforced here (LinkedIn refuses itself) |
| Reactions send / remove (fully qualified emoji) | handlematrix.go, reactions.go | linkedin.rs::react, qualify_emoji, engine_li.rs::li_react | present | |
| Reactions received (summaries, realtime) | handlelinkedin.go onRealtimeReactionSummaries | linkedin.rs::apply_summaries, on_update (Reaction) | present | |
| Who reacted (GetReactors) | reactions.go GetReactors | - | left | counts only; query ID kept in config (q_reactors) |
| Received content: images, files, audio, video, GIF (external media), forwarded, away message, call, video meeting, unavailable | connector/tomatrix.go | linkedin/content.rs::shown, part | present | |
| Shared feed post (hostUrnData) preview | tomatrix.go convertHostURNToMatrix, messages.go GetFeedDashUpdates | linkedin/content.rs (link only) | left | we show the post's public link, not its fetched preview |
| Edits received | tomatrix.go convertEditToMatrix | linkedin.rs::apply_message | present | |
| Rich text received (bold, italic, links, lists, mentions as pills) | linkedinfmt/ | linkedin/content.rs | left | shown as plain text; mention spans are parsed (types.rs::mentions) but not shown as pills |
| Media links refreshed when expired (direct media) | connector/directmedia.go | linkedin.rs::download, fresh_url | present | |
| History (backfill) | connector/backfill.go FetchMessages | linkedin.rs::want_older, load_older, messages_before | present | |
| Search people | startchat.go SearchUsers, search.go | linkedin.rs::search, types.rs::parse_typeahead, engine_li.rs::li_search_users | done | falls back to known people offline |
| Start a DM (existing conversation or new) | startchat.go ResolveIdentifier/CreateChatWithGhost | linkedin.rs::open_dm, draft_room, engine_li.rs::li_start_chat | done | new chats made by their first message (bridge sends a "New chat" text instead) |
| Create a group | startchat.go CreateGroup, messages.go NewChat | engine_li.rs::li_create_group, linkedin.rs::create_message (hostRecipientUrns, conversationTitle) | done | created on LinkedIn by its first message |
| Rename group | handlematrix.go HandleMatrixRoomName | linkedin.rs::rename, engine_li.rs::li_set_room_name | done | |
| Add / remove members, leave | handlematrix.go HandleMatrixMembership | linkedin.rs::add_people, remove_people, engine_li.rs::li_set_membership | done | |
| Block a person (DM) | connector/blocks.go, linkedingo/blocks.go | linkedin.rs::block, engine_li.rs::li_set_blocked | done | unblock only in LinkedIn's settings (bridge: NoUnblock too) |
| Blocked state synced from LinkedIn's block list | blocks.go syncBlockedUsers/resyncUserBlock | - | left | the list is read only when blocking |
| Push notifications (Android push registration) | connector/push.go, linkedingo/push.go | - | impossible | registers a push token of LinkedIn's own app with LinkedIn; Mosaik keeps the realtime stream instead |
| Power levels, events_default, relay, double puppeting, bot commands, provisioning, spaces | connector (bridgev2) | - | impossible | specific to Matrix |
| Room features / capabilities IDs, ffmpeg | capabilities.go | engine.rs::room_caps, linkedin.rs::room_caps | impossible | Matrix room features; Mosaik's equivalent is room caps (present) |
| Legacy timestamps migration | connector/legacytimestamps.go | - | impossible | migration of the bridge's own database |

## Interface

The new-chat screen, groups, rename, members, leave and block buttons follow the network and
room caps (`engine.rs`: `start_chat`, `search_users`, `create_group`, `block`; room caps
`rename`, `members`, `leave`, `block`), already read by the Android app (Repo.kt) and the desktop.
No interface was added in this session.
