# Google Messages (RCS): Mosaik against mautrix-gmessages

What the open bridge mautrix-gmessages (read as a description of the protocol only) does, and
where Mosaik does the same. Mosaik takes only the phone's RCS chats from Google Messages: its
SMS chats come through Mosaik's own SMS module (sms.rs), by design.

Our code: `rust/omnicore/src/gm.rs`, `src/gm/` (gaia.rs: account pairing, pblite.rs,
media.rs, msg.rs, errors.rs), wired; `engine_gm.rs` in `engine*.rs` (look for `gm.` / `crate::gm`).

States: **present** (was there before this session), **done** (this session), **left** (to do),
**impossible** (Matrix-only or needs a server). "engine done, UI to do": the engine has it but
the Android/desktop app has no screen for it yet.

## Connection and pairing

| Function | Bridge (file) | Mosaik (file::function) | State | Note |
|---|---|---|---|---|
| QR code pairing (RegisterPhoneRelay, long poll waits for the pair event) | libgm/pair.go | gm.rs::start_pair, register_relay, paired_in | present | |
| Google account pairing with emoji (SignInGaia, UKEY2 handshake) | libgm/pair_google.go, connector/login.go | gm/gaia.rs, gm.rs::google_pair | present | |
| Pairing errors: wrong emoji, cancelled, timed out, superseded | login.go | gm/gaia.rs::finish_error | present | |
| Pairing errors: no phone on the account, phone not answering | login.go | gm.rs::google_pair | present | |
| Pairing error 49 "attestation required" reported on its own | login.go, events/ready.go (commit fa8b5af) | gm/errors.rs::GoogleError::pairing_refusal, gm.rs::sign_in / rpc / google_pair | done | own message, translated |
| Pairing error "caller has no permission" (Workspace / supervised account) | login.go, events/ready.go | gm/errors.rs::GoogleError::pairing_refusal | done | own message, translated |
| Error bodies read as ErrorResponse, or the basic {type, message} form | libgm/http.go | gm/errors.rs::GoogleError::parse | done | pblite and binary |
| Re-pair with the saved cookies after an unpair | login.go (repair) | - | left | |
| Token renewal (RegisterRefresh, signed with the P-256 key) | libgm/session_handler.go | gm.rs::refresh_token | present | |
| Unpair (RevokeRelayPairing / UNPAIR_GAIA_PAIRING) | libgm/client.go | gm.rs::logout | present | |
| Pairing revoked from the phone | handlegmessages.go (RevokePairData) | gm.rs::paired_in -> unpaired | present | |
| Google session ended (GaiaLoggedOut, invalid credentials) | handlegmessages.go::invalidateSessionIfCredentialError | gm.rs::run (401/403: token renewal) | left | shown only as disconnected |
| Long poll, acks, replayed messages taken as old | libgm/longpoll.go | gm.rs::poll_once, send_acks | present | |
| Active session (GET_UPDATES), browser presence answer | libgm/methods.go | gm.rs::set_active, updates_in | present | |
| User alerts (another browser took over, phone database sync, battery) | handlegmessages.go::handleUserAlert | - | left | |
| Phone not responding / ping | libgm/client.go, handlegmessages.go | - | left | |
| Resync of what was missed after a reconnect | chatsync.go::SyncConversations | gm.rs::connect -> list_conversations | present | 50 latest chats, 25 messages of the 30 latest |
| Settings event (SIM cards, RCS on) | handlegmessages.go::handleSettings | - | left | |
| Push when the long poll is down (web push) | connector/push.go | - | impossible | needs a push server |

## Receiving

| Function | Bridge (file) | Mosaik (file::function) | State | Note |
|---|---|---|---|---|
| Texts | handlegmessages.go::ConvertGoogleMessage | gm.rs::message_in | present | |
| Photos, videos, audio, files (download, AES-GCM chunks) | libgm/media.go, crypto/aesgcm*.go | gm/media.rs::decrypt, gm.rs::media_content / download, engine_gm.rs::gm_download | done | was a stand-in text |
| Media still downloading on the phone, filled in when ready | handlegmessages.go::HandleExisting | gm.rs::message_in_room (PENDING_MEDIA) | done | |
| Full-size image on request | GET_FULL_SIZE_IMAGE | - | left | |
| Location | MessageInfo.locationContent | gm/msg.rs::Message::parse | done | its text and map picture |
| Link previews | handlegmessages.go::addLinkPreviewImage | - | left | |
| Replies | ReplyMessage | gm.rs::message_in_room | done | |
| Reactions (several per message, custom emoji) | handlegmessages.go::ReactionSyncEvent | gm.rs::reactions_in, gm/msg.rs::reaction_emoji | done | full set each time (keep_reactions) |
| Message deleted (MESSAGE_DELETED) | handlegmessages.go | gm.rs::message_in_room -> inbox.redact | done | |
| Outgoing status: delivered, read, failed | messagestatus.go, handleRemoteEcho | gm/msg.rs::outgoing, gm.rs::message_in_room | done | |
| Typing | handlegmessages.go (TypingData) | gm.rs::typing_in | done | |
| Group senders' names | chatinfo.go | gm.rs::conversation_in (set_member) | present | |
| Avatars (participant thumbnails, group icon URL) | chatinfo.go | - | left | |
| Read on the phone (chat unread flag) | chatsync.go::syncReadState | - | left | |
| Marked unread on the phone | chatsync.go::queueMarkUnread | - | left | |
| Group events (joined, left, renamed) | handlegmessages.go (tombstones) | gm.rs::message_in (skipped) | left | |
| Chat deleted / archived / spam on the phone | chatsync.go::syncConversation | gm.rs::conversation_in (HIDDEN_STATUSES) | left | not created when deleted/spam/blocked; an existing chat isn't removed, archive not carried |
| Message for a chat not seen yet (fetch it first) | handlegmessages.go::getChatInfoWithFetch | gm.rs::message_in -> get_conversation (GET_CONVERSATION) | done | was dropped |
| DM moved to a new conversation ID (re-ID, no duplicate) | chatsync.go::deduplicateDM, commit 721041a | gm.rs::dedup_dm, note_dm, conversation_in | done | |

## Sending

| Function | Bridge (file) | Mosaik (file::function) | State | Note |
|---|---|---|---|---|
| Texts | handlematrix.go::HandleMatrixMessage | gm.rs::send_text | present | |
| Replies | handlematrix.go (ReplyPayload) | gm.rs::send_text | present | |
| Photos, videos, audio, files (upload) | libgm/media.go::UploadMedia | gm.rs::send_media / upload, engine_send.rs -> engine_gm.rs::gm_send_media | done | caption in the same message; no ogg to m4a conversion |
| Reactions (add, remove, switch) | handlematrix.go::HandleMatrixReaction | gm.rs::react, engine_gm.rs::gm_react | done | |
| Delete for me (DELETE_MESSAGE) | handlematrix.go::HandleMatrixMessageRemove | gm.rs::delete_message, engine.rs::hide_message -> engine_gm.rs::gm_hide_message | done | RCS has no unsend for everyone |
| Edits | - | - | impossible | Google Messages has no edit |
| Read receipts (MESSAGE_READ) | handlematrix.go::HandleMatrixReadReceipt | engine.rs::send_read -> gm.rs::mark_read | present | |
| Typing (TYPING_UPDATES) | handlematrix.go::HandleMatrixTyping | gm.rs::typing, engine_gm.rs::gm_typing | done | |
| Resend a failed message | RESEND_MESSAGE | - | left | |
| Stickers (Google sticker packs) | connector/stickers.go | - | left | |
| Send timeouts (no echo / no answer) | capabilities.go OutgoingMessageTimeouts | gm.rs::rpc (30 s) | present | |
| Send refused for a moment (FAILURE_2/3) tried again 3/8/20 s | handlematrix.go::HandleMatrixMessage | gm.rs::send_parts | done | |

## Chats

| Function | Bridge (file) | Mosaik (file::function) | State | Note |
|---|---|---|---|---|
| List chats (inbox) | chatsync.go | gm.rs::list_conversations | present | |
| Archived chats folder | chatsync.go | - | left | |
| History (latest messages) | backfill.go | gm.rs::list_messages | present | |
| Older history (cursor) | backfill.go::FetchMessages | gm.rs::want_older / load_older, engine.rs::timeline -> engine_gm.rs::gm_want_older | done | 25 per page |
| Start a chat with a number (GET_OR_CREATE_CONVERSATION) | startchat.go::ResolveIdentifier | - | left | |
| Create a group | startchat.go::CreateGroup | - | left | |
| Contacts (LIST_CONTACTS, LIST_TOP_CONTACTS) | startchat.go | - | left | |
| Rename a group | handlematrix.go::HandleMatrixRoomName | - | left | |
| Add / remove members, leave | handlematrix.go::HandleMatrixMembership | - | left | |
| Delete a chat | handlematrix.go::HandleMatrixDeleteChat | - | left | |
| Mute / unmute | handlematrix.go::HandleMute | - | left | |
| Mark unread | handlematrix.go::HandleMarkedUnread | - | left | |
| Block / report | handlematrix.go::HandleMatrixBlockUser | - | left | |
| SMS / MMS chats | everywhere | sms.rs | impossible | by design: Mosaik's own SMS module |

## Matrix only

| Function | Bridge (file) | State | Note |
|---|---|---|---|
| Relay mode, double puppeting, power levels, spaces | bridgev2 | impossible | Matrix concepts |
| Bot commands (set-active, reconnect…) | connector | impossible | Matrix bot |
| Provisioning API, bridge state to Matrix | connector, bridgestate.go | impossible | Matrix server |
| Direct media (Matrix media served from the phone) | directmedia.go | impossible | Matrix server |
| Image pack import | stickers.go | impossible | Matrix image packs |
| Database migrations, stable portal IDs | portalmigrate.go, stableid.go, gmdb | impossible | bridge database |
