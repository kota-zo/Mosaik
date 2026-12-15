# Telegram: Mosaik against the Beeper bridge (mautrix-telegram)

Reference: `ref/mautrix-telegram` at `origin/HEAD` (2026-12-13), read for the protocol facts
only (AGPL: nothing copied). Mosaik's side: `rust/omnicore/src/tg.rs`, `src/tg/`,
`src/tg_format.rs`, `src/tg_session.rs`, `src/engine_tg.rs` (grammers, layer 234).

States: **present** (already in Mosaik), **done** (added in this session), **left** (to do),
**impossible** (Matrix-only or needs a server; reason given).

## Connection and login

| Function | Bridge (file) | Mosaik (file::function) | State | Note |
|---|---|---|---|---|
| Phone login: number, code, 2FA password | loginphone.go, login.go | tg.rs::login_phone, login_code, login_password | present | |
| Login errors as sentences (flood, banned, invalid number/code) | login.go `loginRespError` | tg.rs::login_err | present | |
| QR login (scan with a logged-in app) | loginqr.go | tg.rs::qr_token, qr_finish (Mosaik's own phone accepts) | present | engine done; the QR is accepted by Mosaik on the phone (link/), not shown for the official app |
| Bot login | loginbot.go | — | impossible | Mosaik is a person's client; bots have no inbox to read |
| Logout on Telegram's side | client.go `LogoutRemote` | tg.rs::logout, sign_out | present | |
| Session revoked from another device: logged out, no retry loop | client.go `onAuthError`, `checkAuthAfterPing` | tg.rs::receive (`signed_out_already`) | done | before: the update loop retried every 5 s forever |
| Back off between failed dials to a DC (#1271) | gotd/pool/backoff.go | tg/backoff.rs::DialBackoff; tg.rs::picture, download, receive | done | per DC, our side (grammers unchanged) |
| Wait for the connection while it starts (direct download, #1265) | directdownload.go | tg.rs::download, ready_client | done | |
| CONNECTION_NOT_INITED, FLOOD_WAIT outside login | gotd middlewares | tg/reinit.rs | present | |
| Network change: reconnect and catch up | client.go `runInBackground` | tg.rs::restart | present | |
| Proxy (bridgev2 proxy, per-DC, #1269 #1270) | proxy.go | — | impossible | a server-side setting of the bridge; the app connects from the phone's own network |
| Push notifications (FCM/APNs registration) | push.go | — | impossible | needs Telegram's push server for a registered app; Mosaik keeps its own connection |
| Device/app identity in initConnection | client.go `deviceConfig` | client_id.rs::telegram_params | present | |
| Bridge state (connected, transient, bad credentials) | client.go `FillBridgeState` | tg.rs::bridge_state | present | |

## Chat list and history

| Function | Bridge (file) | Mosaik (file::function) | State | Note |
|---|---|---|---|---|
| Dialog sync with unread/mention counts | chatsync.go `syncChats` | tg.rs::load_dialogs | present | first 300 chats |
| Archive (folder 1) | chatsync.go | tg/chat_state.rs::load_archive | present | |
| Muted / pinned / archived both ways | handletelegram.go `onNotifySettings`, `onPinnedDialogs`; handlematrix.go `HandleMute`, `HandleRoomTag` | tg/chat_state.rs | present | |
| Marked unread both ways | handletelegram.go | tg/read_sync.rs | present | |
| Forum topics as chats | chatsync.go `syncForumTopics` | tg.rs::load_topics, topic_room | present | |
| Topic history deduplicated against all chats (#1264) | backfill.go | tg.rs::load_older + inbox dedup by remote ID | present | a topic's messages are routed by their topic header, never kept in another chat |
| Older messages (backfill) | backfill.go `FetchMessages` | tg.rs::want_older, load_older | present | no takeout session (not needed for a client) |
| Basic group upgraded to supergroup: chat moves | handletelegram.go `migrateChat` | — | left | the old chat stays, the supergroup opens as a new one |
| Chat pictures | tomatrix.go `convertChatPhoto` | tg.rs::picture | present | |
| Name / username changes of people | handletelegram.go `onUserName` | tg.rs::store (names from messages) | left | names refresh with their next message only |
| Sponsored messages in channels | handlematrix.go `pollSponsoredMessage` | — | left | product choice: not shown |
| Community dialogs (chat folders as spaces) | chatsync.go `syncCommunityDialog` | — | impossible | Matrix spaces |

## Receiving

| Function | Bridge (file) | Mosaik (file::function) | State | Note |
|---|---|---|---|---|
| Text with formatting (bold, italic, code, pre, spoiler, quote, links) | telegramfmt/ | tg.rs::ents_of, tg_format.rs::to_html | present | |
| Mentions (MentionName entities) as user links | telegramfmt/ | — | left | the name stays as text |
| Custom emoji in text | telegramfmt/ | — | left | shown as their fallback character |
| Photos, videos, GIFs, voice notes, audio, files, stickers (WebP/TGS/WebM) | tomatrix.go `convertMediaRequiringUpload` | tg.rs::content | present | downloaded on demand |
| Round video notes | tomatrix.go | tg.rs::content (as video) | present | |
| Locations, venues, live locations | tomatrix.go `convertLocation` | tg.rs::media_card | present | |
| Contacts, dice, games, polls, to-do lists, giveaways, invoices, stories | tomatrix.go | tg.rs::media_card | present | |
| Link previews | tomatrix.go `webpageToBeeperLinkPreview` | tg.rs::content | present | |
| Captions with formatting | tomatrix.go | tg.rs::content | left | caption kept as plain text |
| Forwarded messages marked as forwarded | tomatrix.go `addForwardHeader` | tg.rs::content, forwarded_from | done | a text gets "Forwarded from X:" (both apps); a file gets the mark (desktop shows it; Android: interface to do) |
| Replies (and replies in topics) | tomatrix.go | tg.rs::store, topic_and_reply | present | |
| Service messages: members added/joined/left/removed, title, photo, pins, calls, timer | handletelegram.go `handleServiceMessage`, tomatrix.go `convertServiceToMatrix` | tg/service.rs::notice | done | gifts, boosts, themes, screenshots, group creation stay hidden |
| Timer of disappearing messages | tomatrix.go | tg.rs::on_action, on_raw | present | |
| View-once media, read once | handletelegram.go `onViewLimitedMediaRead` | engine_tg.rs::tg_view_once_opened | present | |
| Edits | handletelegram.go `onMessageEdit` | tg.rs::receive | present | |
| Deletions | handletelegram.go `onDeleteMessages` | tg.rs::receive | present | |
| Reactions (people's, or counts) | reactions.go | tg.rs::apply_reactions | present | |
| Custom emoji reactions | reactions.go `transferEmojisToMatrix` | — | left | left out (no character) |
| Read receipts in private chats and small groups | handletelegram.go `updateReadReceipt` | tg.rs::on_raw (ReadHistoryOutbox) | present | |
| Read receipts in supergroups and channels | handletelegram.go | tg.rs::on_raw (ReadChannelOutbox) | done | |
| Own reads on other devices | handletelegram.go `onOwnReadReceipt` | tg/read_sync.rs | present | |
| Typing (people, groups, topics) | handletelegram.go `handleTyping` | tg.rs::on_raw | present | |
| Online status | handletelegram.go | tg.rs::on_raw (UserStatus) | present | |
| Blocked from another device | handletelegram.go `onPeerBlocked` | tg/groups.rs::opened (read when opened) | present | not live |
| Poll results | polls.go | tg.rs::on_poll | present | |
| Calls (incoming, audio) | handletelegram.go `onPhoneCall` (notice only) | tg/call.rs, tg/voip.rs | present | Mosaik answers them, the bridge does not |

## Sending

| Function | Bridge (file) | Mosaik (file::function) | State | Note |
|---|---|---|---|---|
| Text with formatting, link preview on/off | handlematrix.go `HandleMatrixMessage` | tg.rs::send_text | present | |
| Mentions | matrixfmt/ | — | left | "@Name" goes as text |
| Replies, in forum topics | handlematrix.go `makeInputReplyTo` | tg.rs::send_text, reply_to | present | |
| Photos, videos, GIFs, voice notes, audio, files | handlematrix.go `transferMediaToTelegram` | tg.rs::send_file_once | present | |
| Voice notes with their waveform | handlematrix.go (`waveform.Encode`) | tg/send_media.rs::pack_waveform | done | before: a flat line in Telegram's apps |
| Photos over 10 MB sent as files | handlematrix.go | tg.rs::send_file_once | done | |
| Photo Telegram can't process sent again as a file (IMAGE_PROCESS_FAILED) | handlematrix.go | tg.rs::send_file_once | done | |
| Stickers as Telegram stickers (WebP/WebM/TGS, PNG/JPEG converted) | handlematrix.go | tg/send_media.rs::send_sticker | done | before: sent as a file |
| GIF stickers (#1268) | handlematrix.go `gifToWebMParams` (ffmpeg) | tg/send_media.rs::send_sticker (as an animation) | done | no ffmpeg in the app: a GIF goes as Telegram's GIF, not converted to a WebM sticker |
| Locations, venues, live locations | handlematrix.go | tg.rs::send_location, send_live_location | present | |
| View-once media | handlematrix.go `HandleMatrixViewLimitedMedia` | tg.rs::send_file_once | present | offered in private chats only (done: caps) |
| Edits (text and captions) | handlematrix.go `HandleMatrixEdit` | tg.rs::edit | present | |
| Deletions (for everyone) | handlematrix.go `HandleMatrixMessageRemove` | tg.rs::delete | present | |
| Reactions | handlematrix.go `HandleMatrixReaction` | tg.rs::react | present | one reaction (Premium allows 3) |
| Read: history, topics, mentions and reactions | handlematrix.go `HandleMatrixReadReceipt` | tg.rs::mark_read | done | mentions and reactions were left unread on Telegram |
| Typing | handlematrix.go `HandleMatrixTyping` | tg.rs::typing | present | |
| Polls: send, vote, close, voters | polls.go | tg/groups.rs | present | |
| Send errors in plain words (blocked, no rights, slow mode, closed topic…) | handlematrix.go `humaniseSendError` | tg/send_error.rs::plain, send_err | done | edits that change nothing (MESSAGE_NOT_MODIFIED) no longer fail | |
| Long text split / length limits | handlematrix.go `getMaxMessageLength` | — | left | Telegram refuses (now in plain words) |

## Groups and people

| Function | Bridge (file) | Mosaik (file::function) | State | Note |
|---|---|---|---|---|
| Create group | startchat.go `CreateGroup` | tg/groups.rs::create_group | present | |
| Rename, description, picture | handlematrix.go `HandleMatrixRoomName/Topic/Avatar` | tg/groups.rs::set_title, set_about, set_photo | present | |
| Invite, remove, leave | handlematrix.go `HandleMatrixMembership` | tg/groups.rs::add_member, remove_member; tg.rs::leave | present | |
| Invite link | — | tg/groups.rs::invite_link | present | |
| Forum topic creation | — | tg/groups.rs::create_topic | present | |
| Block / unblock | handlematrix.go `HandleMatrixBlockUser` | tg/groups.rs::set_blocked | present | |
| Delete chat (for me / everyone) | handlematrix.go `HandleMatrixDeleteChat` | tg/groups.rs::delete_history | present | |
| Disappearing timer | handlematrix.go `HandleMatrixDisappearingTimer` | tg/groups.rs::set_ttl | present | |
| Members of a group | chatinfo.go `fillChannelMembers` | tg/groups.rs::opened | present | first 200 |
| Admin rights, anonymous admins, closed topics (#1267, 25ce1557, #1272) | chatinfo.go | — | impossible | Matrix power levels; Telegram itself refuses a post in a closed topic to non-admins (now said in plain words) |
| Start a chat by username | startchat.go `resolveUsername` | tg/people.rs::resolve | present | |
| Start a chat by phone number | startchat.go `resolvePhone` | tg/people.rs::resolve | done | contacts.resolvePhone |
| Start a chat by user ID or t.me link | startchat.go `resolveUserID`, `usernameRe` | tg/people.rs::resolve, parse_who | done | IDs: people the session already knows |
| Contact list from Telegram | startchat.go `GetContactList` | tg/people.rs::contacts, engine_wa.rs::contacts_as | done | contacts.getContacts, merged with the chats' people |
| Search people on Telegram | startchat.go `SearchUsers` | tg/people.rs::search_people, engine_wa.rs::search_users_as | done | contacts.search |
| Report spam | capabilities.go `ReportSpam` | — | left | |
| Sticker packs | imagepack.go `DownloadImagePack` | tg/stickers.rs::sticker_pack | present | |
| Upload emoji packs, list packs (bot commands) | imagepack.go | — | impossible | bridge bot commands |
| Stories (post own) | — | tg/story.rs | present | |
| Calls (audio) | — | tg/call.rs | present | video: left |

## Matrix-only parts (impossible in Mosaik)

Power levels, Matrix spaces, relay mode, double puppeting, bot commands (`sync`, `emoji-pack`,
`upgrade`, `join`), provisioning API, bridge info and capability state events, Beeper's
direct media proxy and push gateway: they exist to put Telegram into a Matrix server, which
Mosaik does not have.
