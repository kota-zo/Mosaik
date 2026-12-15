# WhatsApp: parity with the Beeper bridge (mautrix-whatsapp)

Reference: mautrix-whatsapp `origin/HEAD` (Dec 11, 2026) and the whatsmeow calls it makes; our
engine uses whatsapp-rust (pinned in `ref-versions.txt`). Paths below are under
`rust/omnicore/src/`. State: **present** (already there), **done** (this session), **left**
(to do), **impossible** (with the reason). "Engine done, UI to do": the engine has it, the
app has no screen for it yet.

## Messages received (msgconv/from-whatsapp.go)

| Function | Bridge (file) | Mosaik (file::function) | State | Note |
|---|---|---|---|---|
| Text, extended text, formatting | msgconv/wa-text.go | wa.rs::content, wa/format.rs::apply | present | |
| Link previews | wa-text.go | wa/cards.rs::link_preview | present | |
| Mentions, @all | wa-text.go | wa.rs::ingest (com.omnichat.mentions) | present | |
| Replies | from-whatsapp.go (contextInfo) | wa.rs::ingest (m.in_reply_to) | present | |
| Image, video, audio, voice, document, sticker, Lottie sticker | wa-media.go | wa.rs::content | present | |
| Round video note (ptvMessage) | from-whatsapp.go | wa.rs::content | done | shown as a video, `com.omnichat.video_note` |
| Album (albumMessage) | wa-media.go::convertAlbumMessage | — | present (choice) | the album header is not shown; its photos come one by one, as before |
| HD replacement of a photo/video | handlewhatsapp.go::makeHDMediaReplacementEdit | — | left | the HD copy (associated child) shows as a second message |
| Sticker packs | wa-sticker.go | engine_stickers.rs::wa_pack_content | present | |
| Location, live location | wa-location.go | wa.rs::content, wa/extras.rs::live_moved | present | |
| Contact(s) (vCard) | wa-contact.go | wa/cards.rs::contacts_content | present | |
| Polls v1..v6 and votes | wa-poll.go | wa/manage.rs::poll_in, vote_in | present | |
| Events and answers | wa-misc.go::convertEventMessage | wa/cards.rs::event, wa/events.rs | present | |
| Event invitation (eventInviteMessage) | wa-misc.go::convertEventInviteMessage | wa/cards.rs::event_of_invite | done | |
| Pin / unpin, keep in chat | wa-misc.go | wa.rs::ingest, wa/events.rs::note_pin | present | |
| Pin "always" (explicit 0 s) | whatsmeow / whatsapp-rust c6711e5 | wa/events.rs::pin_secs | done | it used to end after 7 days |
| Status mention (status / group status) | wa-misc.go::convertStatusMentionMessage | wa/cards.rs::other | done | line "Mentioned this chat in a status" |
| Meta AI rich answers | wa-misc.go::convertRichResponseMessage | wa/cards.rs::other | done | text of the parts |
| Payments | wa-misc.go::convertPaymentMessage | wa/cards.rs::other | done | line + note; amounts not shown |
| One-time code placeholder | wa-misc.go::convertPlaceholderMessage | wa/cards.rs::other | done | |
| Group invite card | wa-misc.go::convertGroupInviteMessage | wa/cards.rs::group_invite, wa/extras.rs::join_invite | present | |
| Message history notice | wa-misc.go::convertMessageHistoryNotice | wa/cards.rs::other | done | short line, receivers not named |
| Disappearing timer change (protocol) | wa-misc.go::convertEphemeralSettingMessage | wa/notices.rs::timer_changed | done | Signal's texts reused |
| Channel comment (encCommentMessage) | from-whatsapp.go | wa/cards.rs::other | done | "not supported" line, as the bridge |
| Buttons, lists, templates, interactive + answers | wa-business.go | wa/cards.rs::business, wa/answers.rs | present | |
| Unknown message type | wa-misc.go::convertUnknownMessage | — | left | nothing shown; a generic line needs a list of protocol-only messages to keep hidden |
| View once | from-whatsapp.go | wa.rs::ingest (com.omnichat.view_once) | present | |
| Edits (text and caption) | handlewhatsapp.go | wa.rs::ingest, Inbox::edit_caption | present | |
| Deletions (revoke), author/admin check | handlewhatsapp.go | wa.rs::ingest, wa/identity.rs::may_change | present | |
| Reactions | handlewhatsapp.go | wa.rs::ingest | present | |
| Undecryptable message: placeholder, replaced on retry | events.go::WAUndecryptableMessage, handlewhatsapp.go | wa/notices.rs::on_unreadable, drop_pending | done | |
| Meta AI undecryptable notice (b966ff0) | events.go, handlewhatsapp.go::isUnreadableMuseMessage | wa/notices.rs::unreadable_content | done | later bot parts skipped |
| View once unavailable on linked devices | events.go | wa/notices.rs::unreadable_content | done | |
| Restricted chat (sender drop) | events.go | — | impossible | whatsapp-rust has no such unavailable type |
| Media retry (re-upload asked of the phone) | handlewhatsapp.go::handleWAMediaRetry, mediarequest.go | wa/media_retry.rs | present | |
| Statuses (stories) | chatinfo.go::wrapStatusBroadcastInfo | wa.rs::room (status room), stories | present | |
| Broadcast lists | handlewhatsapp.go | wa.rs::room (ignored) | left | messages to own broadcast lists not shown |
| Newsletters/channels: messages, older pages | handlewhatsapp.go, chatinfo.go::wrapNewsletterInfo | wa/extras.rs::channel_older | present | |
| Newsletter join/leave events | handlewhatsapp.go::handleWANewsletterJoin/Leave | — | left | |

## Messages sent (handlematrix.go, msgconv/from-matrix.go)

| Function | Bridge (file) | Mosaik (file::function) | State | Note |
|---|---|---|---|---|
| Text, reply, mentions, @all, link preview | from-matrix.go | wa.rs::send_text | present | |
| Image, video, GIF, audio, voice, document, sticker | from-matrix.go | wa.rs::send_media_once | present | |
| MP4 with moov after mdat: faststart (40d4788) | mp4fragments.go::mp4NeedsRemux + ffmpeg | wa/mp4.rs::faststart | done | in Rust, no ffmpeg |
| Fragmented MP4 remux | mp4fragments.go + ffmpeg | — | left | needs a real remuxer; sent as it is |
| WebM/MOV/GIF conversion | from-matrix.go (ffmpeg) | — | impossible | no ffmpeg in the app; the phone app picks MP4 |
| File transfers via disk (3e81c22) | from-matrix.go | — | impossible | bridge-side memory change; our files are already on disk/in memory once |
| Location, live location | from-matrix.go | wa.rs::send_location, engine_send.rs::send_live_location | present | |
| Contact card | — | wa/extras.rs::send_contact | present | |
| Poll create / vote | handlematrix.go::HandleMatrixPollStart/Vote | wa/manage.rs::send_poll, vote | present | |
| Event create / answer | — | wa/events.rs::send_event, answer_event | present | |
| Reaction add/remove | HandleMatrixReaction(Remove) | wa.rs::react | present | |
| Edit (text, caption) | HandleMatrixEdit | wa.rs::edit, edit_caption | present | |
| Delete for everyone | HandleMatrixMessageRemove | wa.rs::revoke | present | |
| Read receipts, played | HandleMatrixReadReceipt | wa.rs::mark_read, mark_played | present | |
| Typing | HandleMatrixTyping | wa.rs::typing | present | "recording" not sent (composing only) |
| Pin message | — | wa/events.rs::pin_message | present | |
| View once send | — | wa.rs::send_media_once(view_once) | present | |
| Forward | — | engine_local.rs (re-send) | present | |
| Disappearing timer | HandleMatrixDisappearingTimer | wa/manage.rs::set_disappearing | present | |

## Chats, groups, people

| Function | Bridge (file) | Mosaik (file::function) | State | Note |
|---|---|---|---|---|
| Create group | startchat.go::CreateGroup | wa/manage.rs::create_group | present | |
| Name, topic, avatar | HandleMatrixRoomName/Topic/Avatar | wa/manage.rs::set_group_* | present | |
| Add / remove / leave | HandleMatrixMembership | wa/manage.rs::set_member | present | |
| Add refused by privacy (403) → invitation sent | HandleMatrixMembership | wa/group_admin.rs::add_member | done | refusals were taken for success |
| Promote / demote admins | HandleMatrixMembership (power levels) | wa/group_admin.rs::set_group_admin via set_membership("promote"/"demote") | done | engine done, UI to do |
| Announce / locked / join approval | (group info) | wa/group_admin.rs::set_group_setting, dispatch `whatsapp_group_admin` | done | engine done, UI to do |
| Invite link get / reset | commands.go::fnInviteLink | wa/group_admin.rs::group_invite_link | done | engine done, UI to do |
| Join requests list / approve / reject | — | wa/group_admin.rs::join_requests, answer_join_request | done | engine done, UI to do |
| Join by link / invite card | commands.go::fnJoin, fnAccept | wa/extras.rs::join_link, join_invite | present | |
| Group info sync, communities, announcement groups | chatinfo.go::wrapGroupInfo | wa/identity.rs::sync_group | present | |
| Group change notifications | handlewhatsapp.go::handleWAGroupInfoChange | wa/identity.rs::on_group_update | present | |
| Joined a group (event) | handlewhatsapp.go::handleWAJoinedGroup | — | left | room comes with the first message |
| Start chat by phone, contact list, search | startchat.go | wa/manage.rs::lookup, engine_wa.rs | present | |
| LID / phone number merge | lidmigrate.go | wa/identity.rs | present | |
| Names, avatars, contacts resync | userinfo.go | wa/identity.rs | present | |
| Block / unblock | HandleMatrixBlockUser | wa/manage.rs::set_blocked | present | |
| Blocklist sync | handlewhatsapp.go::resyncBlocklist | — | left | |
| Own profile name/about/avatar | client.go::syncRemoteProfile | wa/manage.rs::set_name/about/avatar | present | |
| Mute / archive / pin / mark unread / star (both ways) | HandleMute, HandleRoomTag, HandleMarkedUnread | wa/chat_state.rs, wa/push.rs | present | |
| Delete chat (both ways) | HandleMatrixDeleteChat, handleWADeleteChat | wa/manage.rs::delete_chat, wa/chat_state.rs::on_delete_chat | present | |
| Clear chat from phone | (whatsmeow ClearChat) | wa/chat_state.rs::on_clear_chat | done | |
| Delete for me from phone | handlewhatsapp.go::handleWADeleteForMe | wa/chat_state.rs::on_delete_for_me | done | |
| Labels | — | — | left | not in the bridge either |
| Identity (security code) change notice | handlewhatsapp.go::handleWAIdentityChange | — | left | |
| Meta AI chat | muse.go, lidmigrate.go | wa.rs::room ("Meta AI") | present | |

## Connection, history, presence, calls

| Function | Bridge (file) | Mosaik (file::function) | State | Note |
|---|---|---|---|---|
| QR / pairing code login | login.go | wa.rs::connect (coordinator) | present | 54dbebe: error wording only |
| Client closed on disconnect (48fd7c5) | mclient.go, client.go::Disconnect | wa.rs::disconnect | done | keepalive no longer left running |
| Logout | client.go::LogoutRemote | wa.rs::logout | present | |
| Bridge state, phone offline warning | phoneping.go | wa/phone.rs | present | |
| Stream replaced / temporary ban / client outdated notice | handlewhatsapp.go | — | left | shown as a plain disconnect |
| History sync (full) | backfill.go::handleWAHistorySync | wa.rs::history_conversation | present | |
| On-demand older messages | backfill.go::fetchMessagesFromPhone | wa/older.rs::ask_older | present | |
| On-demand with the history's chat JID (673948d, 4a73372) | backfill.go, wadb/conversation.go | wa/older.rs::request_chat, note_history_chat | done | |
| Read state from history | backfill.go::historySyncReadUpTo | wa/read_sync.rs | present | |
| Presence (online, last seen), ghost mode | client.go::updatePresence | wa.rs::view, on_event Presence | present | |
| Typing received | handleWAChatPresence | wa.rs::on_event ChatPresence | present | |
| Calls (audio, video) | handleWACallStart (notice only) | wa/call.rs | present | beyond the bridge |
| Privacy settings | — | — | left | not in the bridge either |
| Direct media, provisioning, relay, double puppeting, bot commands, power levels as Matrix rooms, spaces, image pack import | directmedia.go, commands.go, capabilities.go (Provisioning) | — | impossible | Matrix-only or needs a server |
| Analytics client (mclient) | mclient.go | — | impossible | Beeper's own metrics |
