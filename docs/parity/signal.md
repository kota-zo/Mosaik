# Signal: parity with the mautrix-signal bridge

Compared with mautrix-signal at `origin/HEAD` (2026-12-14, libsignal v0.109.3). The bridge is
read as a description of the protocol only. Mosaik's Signal engine is its own Rust code in
`rust/omnicore/src/signal/` and does not depend on libsignal: `wacore-libsignal` in Cargo.lock
comes with WhatsApp and Messenger, and Signal does not use it.

States: **present** (already in Mosaik), **done** (added in this session), **left** (still to do),
**impossible** (cannot be done in an app like Mosaik).

| Function | Bridge (file) | Mosaik (file::function) | State | Note |
|---|---|---|---|---|
| Link as a secondary device (QR) | connector/login.go, signalmeow/provisioning.go | signal/link.rs, signal.rs::start_link | present | |
| Transfer archive (history at link time) | signalmeow/backup.go, msgconv/from-signal-backup.go | signal/backup.rs, signal/history.rs | present | |
| Unlink on logout | provisioning.go::Unlink | signal.rs::logout | present | |
| Connection state, reconnect | connector/client.go | signal.rs::connect/reconnect, bridge_state | present | |
| Push registration (FCM/APNs) | signalmeow/pushreg.go | none | impossible | Mosaik keeps its own connection; Signal's push keys belong to Signal's apps |
| Change the linked device's password (libsignal 0.109.3) | libsignal AuthDevicesService.changeDevicePassword | none | left | New in libsignal, not used by the bridge yet. Only matters if the password leaks |
| Receive text, styles, mentions | msgconv/from-signal.go, signalfmt | signal/recv.rs::apply_data, content.rs::render | present | |
| Send text, styles, mentions, links | msgconv/from-matrix.go, matrixfmt | signal/send.rs::send_text, actions.rs::send_text_mentioning | present | |
| Custom emoji / inline image in sent HTML (8c48dbb) | matrixfmt/html.go | none | impossible | Mosaik's composer sends no HTML images or custom emoji |
| Long texts (text attachment) | from-matrix.go / from-signal.go | send.rs, recv.rs::apply_data | present | |
| Link previews | msgconv/urlpreview.go | recv.rs::previews_json, send.rs | present | |
| Photos, videos, files, GIFs | from-signal.go / from-matrix.go | recv.rs::media_content, send.rs::send_media_as, attach.rs | present | |
| Voice messages (AAC) | from-matrix.go (ffmpeg ogg→aac), from-signal.go | send.rs::send_media (voice flag), recv.rs | present | The apps record a format Signal plays, so no ffmpeg; the demuxer fix (256407e) does not apply |
| Stickers (receive, send, packs) | msgconv/imagepack.go, signalmeow/sticker.go | extras.rs::import_sticker_pack, send.rs::send_sticker | present | Uploading a new pack (UploadStickerPack) is left |
| Upload a new sticker pack | signalmeow/sticker.go::UploadStickerPack | none | left | Rarely used |
| View-once media | handlematrix.go::HandleMatrixViewLimitedMedia | extras.rs::view_once_opened, send_media_as | present | |
| Contacts (shared contact cards) | from-signal.go | recv.rs::message_contents | present | Shown as text |
| Location | from-matrix.go (as text with a map link) | engine (send as link) | present | |
| Polls: create, vote, end | handlematrix.go::HandleMatrixPollStart/Vote | extras.rs::send_poll/vote_poll/close_poll | present | |
| Replies (quotes) | from-signal.go / from-matrix.go | recv.rs, send.rs::send_text | present | |
| Reactions | handlematrix.go::HandleMatrixReaction(Remove) | send.rs::react, recv.rs | present | |
| Edits | handlematrix.go::HandleMatrixEdit | send.rs::edit, recv.rs::apply_edit | present | |
| Delete own message for everyone | handlematrix.go::HandleMatrixMessageRemove | send.rs::delete | present | |
| Admin delete in groups (receive) | handlesignal.go (AdminDelete) | recv.rs::apply_data (admin_delete) | done | Only a group admin's delete is applied; ignored in one-to-one chats, as the bridge does |
| Admin delete in groups (send) | handlematrix.go::HandleMatrixMessageRemove | send.rs::delete, engine.rs::redact | done | Engine done, interface to do: the app offers "Delete for everyone" only on one's own messages |
| Pin / unpin a message (receive) | from-signal.go::convertPinToMatrix | recv.rs::message_contents (pin notice) | done | Shown as a notice that replies to the pinned message |
| Pin / unpin a message (send) | none | none | left | The bridge does not send them either |
| Read receipts (send, receive) | handlematrix.go::HandleMatrixReadReceipt | send.rs::send_read, recv.rs::read_by | present | |
| Delivery receipts | signalmeow/receiving.go | recv.rs::delivered | present | |
| Typing (send, receive) | handlematrix.go::HandleMatrixTyping | send.rs::typing, recv.rs | present | |
| Disappearing messages (timer, versions) | handlematrix.go::HandleMatrixDisappearingTimer | expire.rs, recv.rs::note_timer | present | |
| Calls: incoming call notice (1:1) | handlesignal.go::convertCallEvent | recv.rs (call notice) | done | "Incoming call", "Incoming video call", "Call ended" |
| Calls: call made from the phone (sync) | receiving.go (SyncMessage.CallEvent) | recv.rs::apply_sync (call_line) | done | Outgoing one-to-one calls: "Started a call", "Started a video call" |
| Group calls (notice) | receiving.go (GroupCallUpdate) | recv.rs::message_contents | present | |
| Answer or place calls | none | none | impossible | The bridge cannot either (RingRTC) |
| Decryption errors, retry requests | handlesignal.go::wrapDecryptionError, retry.go | retry.rs, recv.rs | present | |
| Safety number changes | handlesignal.go::handleSignalIdentityChange | recv.rs (identity change) | present | |
| Message requests (accept, delete, block, spam) | handlematrix.go::HandleMatrixAcceptMessageRequest | actions.rs::accept_request, sync.rs | present | |
| Block / unblock | handlematrix.go::HandleMatrixBlockUser | actions.rs::set_blocked | present | |
| Report spam | handlematrix.go::reportSpam, sending.go::ReportSpam | none | left | Needs the envelope's server GUID and report token kept per message |
| Delete chat for me (send) | handlematrix.go::HandleMatrixDeleteChat | actions.rs::delete_chat | present | |
| Delete chat for me (receive), ignore local-only and outdated deletes (6aaa41b) | handlesignal.go::handleSignalDeleteForMe | sync.rs::apply_delete_for_me | done | Local-only deletes ignored; a delete without listed messages stops at the sync's time |
| Delete messages / attachments for me (receive) | handlesignal.go::handleSignalDeleteForMe | sync.rs::apply_delete_for_me | present | |
| Storage service (pinned, archived, muted, unread, contacts) | signalmeow/storageservice.go, chatsync.go | storage.rs, chats.rs | present | |
| Contact sync from the phone | handlesignal.go::handleSignalContactList | history.rs::contacts_from | present | |
| Profiles (name, picture) | chatinfo.go, signalmeow/profile.go | profile.rs | present | |
| Keep known profile keys over group state's (81736cc) | signalmeow/groups.go, profile.go | profile.rs::learn_profile_key_if_missing, groups.rs::apply_group_state | done | |
| Number change (PNI) | receiving.go | sync.rs::change_number | present | |
| Groups: read state, members, avatar, description | groupinfo.go, signalmeow/groups.go | groups.rs::fetch_group/apply_group_state | present | |
| Empty group description not decrypted (37d3329) | signalmeow/groups.go::decryptGroup | groups.rs::attribute | present | Already skipped; a test now checks it |
| Group changes in messages | groupinfo.go::groupChangeToChatInfoChange | groups.rs::group_changed | present | |
| Rename, description, avatar, timer | handlematrix.go::HandleMatrixRoom* | groups.rs::rename_group/set_group_description/set_group_avatar/set_group_timer | present | |
| Add members | handlematrix.go::HandleMatrixMembership | groups.rs::add_group_member | present | Added as invited (pending); the bridge adds them as full members when it gets their profile key credential |
| Remove members, cancel invites, leave | handlematrix.go::HandleMatrixMembership | groups.rs::remove_group_member/leave_group | present | |
| Ban | handlematrix.go::HandleMatrixMembership | none | left | Bans need the banned-members actions |
| Accept / refuse an invitation, join requests | handlematrix.go::HandleMatrixMembership | none | left | |
| Member roles (admin / member) | handlematrix.go::HandleMatrixPowerLevels | none | left | No interface in the app for any network either |
| Group access rules, announcements only (set) | handlematrix.go::HandleMatrixPowerLevels | none | left | Read and respected (group_caps), not changed from here |
| Group invite links | groupinfo.go::inviteLinkToJoinRule | none | left | |
| Create a group (and not invite oneself, ef28940) | chatinfo.go::CreateGroup, signalmeow/groups.go::CreateGroup | none | left | Needs expiring profile key credentials (zkgroup) for oneself and the members |
| Start a chat with a known contact | chatinfo.go::CreateChatWithGhost | actions.rs::start_chat, engine_wa.rs::start_chat_as | done | By Signal ID, or by the phone number of a contact known here |
| Find a person by phone number (CDSI) | signalmeow/contactdiscovery.go::LookupPhone | none | left | Needs the SGX-attested CDSI service |
| Find a person by username or username link | signalmeow/username.go | none | left | |
| Contact list for a new chat | chatinfo.go::GetContactList | engine_wa.rs::contacts_as (known people) | present | |
| Device name | signalmeow/devicename.go | link.rs (set at link time) | present | Not renamed later |
| Note to Self | capabilities.go (signalCapsNoteToSelf) | recv.rs / send.rs | present | |
| Capabilities by chat (DM, PNI DM, group) | capabilities.go::GetCapabilities | signal.rs::room_caps, groups.rs::group_caps | present | |
| TLS roots: the new ML-DSA-87 root (libsignal 0.109.2) | libsignal net/certs | net.rs::ROOTS | left | Signal's servers do not use it yet; rustls with ring cannot verify ML-DSA. To add when Signal switches |
| Matrix power levels, spaces, relay mode, double puppeting, bot commands, provisioning API, direct media | connector/commands.go, groupinfo.go, directmedia.go | none | impossible | Matrix-only: Mosaik is the client itself |

## Latest bridge commits (to 2026-12-14)

| Commit | Title | Mosaik |
|---|---|---|
| c511511 | libsignal: update to v0.109.3 | No change to the protocol, SPQR or formats (v0.109.2: new TLS roots, a registration path; v0.109.3: changeDevicePassword). See the table |
| 8c48dbb | msgconv/matrixfmt: add fallback for custom emojis | Does not apply |
| ef28940 | signalmeow/groups: don't add self as pending member when creating groups | Group creation is not in Mosaik yet |
| 256407e | msgconv/from-matrix: specify demuxer explicitly for ffmpeg | Does not apply (no ffmpeg) |
| 37d3329 | signalmeow/groups: don't try to decrypt empty group description | Already right |
| 6aaa41b | handlesignal: ignore local-only and outdated conversation deletes | Done |
| 81736cc | signalmeow/groups: don't replace known profile keys with group state keys | Done |
| 830cebb | capabilities: build room features after ffmpeg path is set | Does not apply |
