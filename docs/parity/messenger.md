# Messenger: parity with the mautrix-meta bridge

What the bridge (`ref/mautrix-meta`, `pkg/connector`, `pkg/msgconv`, `pkg/messagix`) does for
Facebook Messenger, and where Mosaik does the same (`rust/omnicore`). Instagram is out of scope
here. The bridge is read for protocol facts only (AGPL); our code is our own.

Two halves on both sides: Lightspeed (`gateway.messenger.com`, non-encrypted chats, the chat
list, people) and the encrypted chats (Meta's WhatsApp-based stack on
`web-chat-e2ee.facebook.com`; whatsmeow on the bridge side).

States: **present** (was there before), **done** (this session), **left** (to do),
**impossible** (cannot apply to Mosaik, with the reason).

## Connection and login

| Function | Bridge (file) | Mosaik (file::function) | State | Note |
|---|---|---|---|---|
| Login with messenger.com / facebook.com cookies | connector/login.go `MetaCookieLogin` | fb_login.rs (session cookies), messenger.rs::connect | present | The app's login page gives the cookies. |
| Login with e-mail and password | messagix/bloks (native), connector/login.go `MetaNativeLogin` | fb_login.rs::FbLogin::start | present | Classic messenger.com form (`#PWD_BROWSER:5`), not Bloks. |
| Two-factor code | bloks/selenium.go | fb_login.rs::FbLogin::code | present | Classic checkpoint form. |
| Two-factor: choose the method when several are offered | bloks/selenium.go (b0f3eeb) | fb_login.rs::follow → `Step::Web` | present | Any page other than the code form opens Meta's own page, where the method is chosen. |
| Messenger Lite native login (access token, SSO) | messagix/messengerlite*.go | — | impossible | Needs the native app's identity; Mosaik logs in as the web client. |
| Page read: fb_dtsg, lsd, revision, schema version, CAT, preloaded answers | messagix/httpclient/js_module_parser.go, modules.go | msgr/session.rs::parse_page | present | |
| "Open write" experiment flag (gkx 9575, qex 2933/2960/848) | httpclient/modules.go `handleHasteSupportData` (98a15d2) | msgr/session.rs::open_write | done | |
| Lightspeed socket on the DGW gateway, ping, drain, reconnect | messagix/dgw, socket.go | msgr/dgw.rs, msgr/mod.rs::io_loop, messenger.rs::follow_ls | present | |
| Sync of the databases from the page's cursors | messagix/syncManager.go | msgr/mod.rs::initial_sync, sync_request | present | |
| Mailbox resnapshot when the socket only sends sequence bumps (open write) | messagix/mailboxresnapshot.go (98a15d2) | msgr/mod.rs::resnapshot_mailbox | done | GraphQL `LSPlatformGraphQLLightspeedRequestQuery`, only the changed threads applied, then the socket resubscribed from the new cursor; the resubscribe's echo ignored. |
| Native mobile mailbox stream (datascript over flatbuffers) | messagix/nativemailbox*.go, datascript/ (fbdd78f) | — | impossible | Only for Messenger Lite native logins (off by default in the bridge too). |
| GraphQL error 1675004 = rate limited | instameow/graphql.go (38bc585) | msgr/backup.rs::graphql | done | Same Meta GraphQL code on messenger.com. |
| Session expired / logged out detection | connector/handlemeta.go `PermanentErrorEvent` | messenger.rs::expired, logged_out | present | |
| Encrypted half: device registration with the CAT, pre-keys, login | messagix/e2ee-register.go, whatsmeow | msgr/e2ee.rs::register, run, upload_prekeys | present | |
| Encrypted half: CAT refresh errors | connector/handlewhatsapp.go `CATRefreshError` | messenger.rs::start_e2ee (page fetched again on each run) | present | |
| Logout removes the encrypted device | connector/client.go `LogoutRemote` | messenger.rs::logout, msgr/e2ee.rs::logout | present | |
| Push notifications registration | connector/push.go | — | impossible | Mosaik keeps its own connection; no Meta push token for a web client. |

## Receiving

| Function | Bridge (file) | Mosaik (file::function) | State | Note |
|---|---|---|---|---|
| Text messages (non-encrypted) | handlemeta.go `handleMessageInsert`, msgconv/from-meta.go | messenger.rs::apply_ls_message, ls_content | present | |
| Mentions in non-encrypted chats (offsets, lengths, ids, types) | msgconv/textfmt/mentions.go | msgr/ls.rs (insertMessage 19-22), messenger.rs::ls_mentions | done | Shown as `com.omnichat.mentions` (name → person), counted as a mention of the user. |
| Mentions in encrypted chats (`mentionedJID`, "@<fbid>@msgr" in the text) | msgconv/from-whatsapp.go | msgr/e2ee_proto.rs (MessageText field 2), messenger.rs::e2ee_mentions | done | The JID in the text replaced by the name. |
| Text formatting (bold, italic, code, quotes) | msgconv/textfmt/from-meta.go | — | left | Messenger sends Markdown-like text; shown as typed for now. |
| Replies (non-encrypted and encrypted) | from-meta.go, from-whatsapp.go | messenger.rs::apply_ls_message, apply_e2ee_message_as | present | |
| Photos, videos, GIFs, voice, files, stickers (non-encrypted) | from-meta.go `blobAttachmentToMatrix`, `legacyAttachmentToMatrix`, `stickerToMatrix` | messenger.rs::attachment_content, download | present | Fetched from the CDN when first seen. |
| Link cards (XMA) | from-meta.go `xmaAttachmentToMatrix`, `urlPreviewToBeeper` | messenger.rs::card_content | present | |
| Location cards (XMA) | from-meta.go `xmaLocationToMatrix` | messenger.rs::card_content | present | Shown as a link card (title, map link). |
| Call log cards (XMA) | from-meta.go `xmaCallLogToMatrix` | messenger.rs::card_content | present | Shown as the card's title ("Missed call"…). |
| Bloks XMA templates | from-meta.go `xmaBloksTemplateToMatrix` | — | left | Rare (business templates). |
| View-once / ephemeral media | from-meta.go `makeViewOnceError` | messenger.rs::attachment_content (kinds 8/9), media_content (`view_once`) | present | |
| Admin messages (renames, members) | from-meta.go | messenger.rs::ls_content (`m.notice`) | present | |
| Polls (non-encrypted) | handlepoll.go, msgconv/poll.go | msgr/mod.rs `Proc::Poll*`, messenger.rs::apply_poll | present | |
| Polls (encrypted) | from-whatsapp.go | messenger.rs::e2ee_content | present | Shown as a note with the question. |
| Encrypted messages: text, media, location, contact, link previews | from-whatsapp.go | messenger.rs::e2ee_content, media_content | present | |
| Undecryptable messages | handlewhatsapp.go `UndecryptableMessage` | messenger.rs::follow_e2ee | present | |
| Edits (non-encrypted) | handlemeta.go `handleEdit`, events.go `FBEditEvent` | messenger.rs::apply_ls_edit | done | A photo's caption edit keeps the photo; a repeated edit (same count/text) is ignored (fbdd78f). |
| Edits (encrypted) | from-whatsapp.go | messenger.rs::apply_e2ee_message_as | present | Caption edits now keep the media too. |
| Unsend (both halves) | handlemeta.go `handleDeleteMessage`, from-whatsapp.go | messenger.rs::apply_event, apply_e2ee_message_as | present | |
| Reactions (both halves) | handlemeta.go `handleUpsertReaction`/`handleDeleteReaction` | messenger.rs::apply_event, apply_e2ee_message_as | present | |
| Read receipts of others (both halves) | handlemeta.go `handleUpdateReadReceipt`, handlewhatsapp.go `Receipt` | messenger.rs::apply_event, follow_e2ee | present | |
| Read on another device of ours | handlemeta.go `handleMarkThreadRead` | messenger.rs::live_thread_read, own_e2ee_receipt | present | |
| Delivery receipts (encrypted) | handlewhatsapp.go | messenger.rs::follow_e2ee | present | |
| Typing (non-encrypted) | handlemeta.go `handleTypingIndicator` | messenger.rs::apply_event | present | |
| Typing (encrypted, `chatstate`) | handlewhatsapp.go `handleWAChatPresence` | msgr/e2ee.rs::route `chatstate`, messenger.rs::follow_e2ee | done | |
| Chat renamed, picture changed | handlemeta.go `handleUpdateThreadName`, `handleSetThreadImage` | msgr/mod.rs::State::apply, messenger.rs::apply_thread | present | |
| Mute changed elsewhere | handlemeta.go `handleUpdateMuteSetting` | messenger.rs::apply_thread | present | |
| Members added / removed / left | handlemeta.go `handleAddParticipant`, `handleRemoveParticipant` | messenger.rs::apply_event | present | |
| Encrypted group info changes (`w:gp2` notifications) | handlewhatsapp.go `GroupInfo` | — | left | Names and members of encrypted groups come from Lightspeed's thread rows meanwhile. |
| Chat deleted on another device | handlemeta.go `handleDeleteThread` | messenger.rs::apply_event `ThreadDeleted` | left | Bridge skips it when the same answer re-inserts the thread; not done yet (risk of losing a chat on a delete-then-insert). |
| Message requests (folder "pending") | handlemeta.go `handleDeleteThenInsertMessageRequest` | messenger.rs::apply_thread, apply_event `Request` | present | |
| Chat moved to end-to-end encryption | handlemeta.go `handleMoveThreadToE2EE` | messenger.rs::apply_thread (rooms merged by peer) | present | |
| Community chats / sub-threads | handlemeta.go `handleSubthread`, communitysync.go | — | left | Facebook community groups; rare in personal use. |
| Calls (incoming ring, declining) | handlewhatsapp.go `FBCallEvent`, call log | messenger/call.rs | present | Signalling only; answering needs a media stack. |
| Older messages (non-encrypted) | backfill.go, threadbackfill.go | messenger.rs::want_older_plain, msgr/mod.rs::fetch_messages_before | present | |
| Older messages (encrypted, from the PIN backup) | backfill_e2ee.go, securehistory/ | messenger.rs::restore_backup, history_page, msgr/backup.rs, msgr/labyrinth.rs | present | |
| More of the chat list | handlemeta.go `LSUpsertInboxThreadsRange` | msgr/mod.rs::fetch_more_threads | present | |
| Contacts' names and pictures | userinfo.go | msgr/mod.rs::fetch_contacts, messenger.rs::apply_event `Contact` | present | |

## Sending

| Function | Bridge (file) | Mosaik (file::function) | State | Note |
|---|---|---|---|---|
| Text (non-encrypted, task 46) | handlematrix.go `HandleMatrixMessage`, from-matrix.go | msgr/mod.rs::send, messenger.rs::send_text | present | |
| Text (encrypted) | to-whatsapp.go | msgr/e2ee.rs::send_text | present | |
| Mentions (non-encrypted: `mention_data`, "@Name", UTF-16 offsets, type "p") | textfmt/from-matrix.go, socket/threads.go `MentionData` | msgr/mod.rs::send (mentions), messenger.rs::send_text_mentions | done | Wired through engine.rs::send_text_mentions. |
| Mentions (encrypted: "@<fbid>@msgr" + `mentionedJID`) | textfmt/from-matrix.go `ParseWhatsApp` | msgr/e2ee_proto.rs, messenger.rs::send_text_mentions | done | |
| "@everyone" (type "t" with the thread ID) | textfmt/from-matrix.go `RoomMentionToMeta` | — | left | The app has no "@all" for Messenger yet. |
| Replies (both halves) | handlematrix.go | messenger.rs::send_text | present | |
| Photos, videos, voice, files (non-encrypted upload) | handlematrix.go, httpclient/mercury.go | msgr/upload.rs, messenger.rs::send_plain_media | present | |
| Photos, videos, voice, files, stickers (encrypted upload) | to-whatsapp.go, mediadl/upload.go | messenger.rs::send_media | present | |
| Stickers from Messenger's own packs (`sticker_id`) | handlematrix.go `getTrayStickerID`, stickers.go | — | left | Stickers go as images. |
| GIF by URL (`url`, `attribution_app_id`) | socket/threads.go | — | left | GIFs go as files. |
| Reactions (both halves) | handlematrix.go `HandleMatrixReaction` | messenger.rs::react | present | |
| Edits (both halves, 5 times, 15 min) | handlematrix.go `HandleMatrixEdit` | messenger.rs::edit | present | |
| Unsend (both halves) | handlematrix.go `HandleMatrixMessageRemove` | messenger.rs::revoke | present | |
| Delete for me | socket/messages.go `DeleteMessageMeOnlyTask` | msgr/mod.rs::delete_for_me | present | Engine only (the bridge does not offer it either). |
| Read receipts (both halves) | handlematrix.go `HandleMatrixReadReceipt` | messenger.rs::mark_read | present | |
| Typing (non-encrypted, stateless task) | handlematrix.go `HandleMatrixTyping` | msgr/mod.rs::typing | present | |
| Typing (encrypted, `chatstate` composing/paused, audio) | handlematrix.go `HandleMatrixTyping` | msgr/e2ee.rs::chat_presence, messenger.rs::typing | done | |
| Polls: create, vote (non-encrypted) | handlepoll.go | messenger.rs::create_poll, vote_poll | present | |
| Disappearing messages timer (encrypted, 24 h) | handlematrix.go `HandleMatrixDisappearingTimer` | — | left | Moteur à faire, interface à faire. |

## Chats and groups

| Function | Bridge (file) | Mosaik (file::function) | State | Note |
|---|---|---|---|---|
| Rename a group | handlematrix.go `HandleMatrixRoomName` | messenger.rs::rename | present | |
| Group picture | handlematrix.go `HandleMatrixRoomAvatar` | messenger.rs::set_picture | present | |
| Add / remove people, leave | handlematrix.go `HandleMatrixMembership` | messenger.rs::set_member | present | Non-encrypted groups; encrypted groups left. |
| Encrypted groups: add / remove / leave (whatsmeow group calls) | handlematrix.go `HandleMatrixMembership`, `HandleMatrixDeleteChat` | — | left | |
| Accept a message request (encrypted chats in sync group 95) | handlematrix.go `HandleMatrixAcceptMessageRequest` | messenger.rs::accept_request, msgr/mod.rs::sync_group | done | Encrypted threads now default to sync group 95. |
| Delete a chat (encrypted chats in sync group 95) | handlematrix.go `HandleMatrixDeleteChat` | messenger.rs::delete_thread, msgr/mod.rs::sync_group | done | Same. |
| Mute, archive, mark unread | (Lightspeed tasks) | messenger.rs::push_state | present | Beyond the bridge. |
| Block / unblock | handlematrix.go `HandleMatrixBlockUser` | messenger.rs::set_blocked | present | |
| Create a group | startchat.go `CreateGroup` | — | left | Moteur à faire, interface à faire. |
| Start a chat with someone / search people | startchat.go `ResolveIdentifier`, `SearchUsers`, `CreateWhatsAppDM` | — | left | |
| Viewing a chat (hybrid thread key fetch) | handlematrix.go `HandleMatrixViewingChat` | — | impossible | Matrix-side bookkeeping of the bridge's portals. |

## Matrix-only parts of the bridge

| Function | Bridge (file) | State | Note |
|---|---|---|---|
| Bot commands | connector/commands.go | impossible | Matrix bot. |
| Spaces, folders as Matrix spaces, marketplace space | chatinfo.go `wrapFolderInfo`, config | impossible | Matrix spaces. |
| Direct media (media proxy) | connector/directmedia.go | impossible | Matrix media repository; Mosaik downloads from the CDN itself. |
| Uploading sent messages to the encrypted backup | connector/history_upload.go | left | Messages sent from Mosaik are not in Meta's backup on other devices. |
| Sticker pack import to Matrix | connector/stickers.go | impossible | Matrix image packs. |
| Relay mode, double puppeting, provisioning API, power levels | bridgev2 | impossible | Matrix-only. |
