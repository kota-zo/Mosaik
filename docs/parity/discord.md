# Discord: Mosaik vs the mautrix-discord bridge

Reference: `ref/mautrix-discord` at `origin/HEAD` (no new upstream commits on 2026-12-14).
The bridge is read for protocol facts only (AGPL); Mosaik's engine is `rust/omnicore/src/dc*.rs`.

States: **présent** (already in Mosaik), **fait** (done this session), **reste** (to do),
**impossible** (Matrix-only or needs a server).

## Login and connection

| Fonction | Chez le pont (fichier) | Chez Mosaik (fichier::fonction) | État | Note |
|---|---|---|---|---|
| Login with a token | commands.go `fnLoginToken`, provisioning.go `tokenLogin` | dc.rs::login_token | présent | |
| Login with a QR code (remote auth) | remoteauth/client.go `Dial`, `Result` | dc.rs::login_qr_start / login_qr_next | présent | |
| Login with email and password (captcha, 2FA) | — | dc.rs::login_password / login_captcha / login_mfa | présent | Mosaik only |
| Approve another device's QR login | — | dc.rs::approve_remote_auth | présent | Mosaik only |
| Logout, disconnect, reconnect | user.go `Logout`, `Disconnect`, `Connect`; commands `fnReconnect` | dc.rs::logout / disconnect / connect | présent | |
| Gateway resume, invalid session, 4004 logout | discordgo + user.go `invalidAuthHandler` | dc.rs::session | présent | |
| 40002 "verify your account" said to the user | user.go `handlePossible40002` | dc.rs::refusal | fait | shown as the action's error, not as a logout |
| Ping / bridge state | commands `fnPing`, BridgeState | dc.rs::bridge_state | présent | |

## Receiving

| Fonction | Chez le pont (fichier) | Chez Mosaik (fichier::fonction) | État | Note |
|---|---|---|---|---|
| Text, markdown, mentions (users, roles, channels, @everyone) | portal_convert.go `convertDiscordTextMessage`, `convertDiscordMentions`; formatter.go | dc.rs::content, dc_guild.rs::render, richtext.rs | présent | |
| Custom emoji in text | formatter_tag.go | dc_rich.rs::custom_emojis | présent | |
| Rich embeds (title, fields, author, footer, images) | portal_convert.go `convertDiscordRichEmbed` | dc_rich.rs::embeds | présent | |
| Link previews | portal_convert.go `convertDiscordLinkEmbedToBeeper` | dc_rich.rs::embeds | présent | drawn as cards |
| GIF picker links (Tenor/Giphy gifv) shown as the GIF itself | portal_convert.go `isPlainGifMessage`, `convertDiscordVideoEmbed` | dc_parts.rs::plain_gif, embed_media | fait | the app plays it as a video (no loop yet: interface à faire) |
| Video embeds as their own media message | portal_convert.go `convertDiscordMessage` (EmbedVideo) | dc_parts.rs::parts, embed_media | fait | only from Discord's hosts |
| One attachment (image, video, audio, file, voice message, spoiler) | portal_convert.go `convertDiscordAttachment` | dc.rs::content | présent | |
| Several attachments / stickers in one message | portal_convert.go `convertDiscordMessage` (one part each) | dc_parts.rs::parts, store_parts; dc.rs::store | fait | parts stored as `<id>/<attachment id>` |
| Stickers (PNG, APNG, GIF, Lottie) | portal_convert.go `convertDiscordSticker`, attachments.go `convertLottie` | dc.rs::content | présent | Lottie drawn by the app |
| Replies | portal.go `getReplyTarget` | dc.rs::store | présent | |
| Forwarded messages | portal_convert.go (MessageSnapshots) | dc.rs::content | présent | |
| Polls | — (not in the bridge) | polls.rs, dc.rs | présent | Mosaik only |
| Components, slash commands, modals | commands_botinteraction.go (commands only) | dc_rich.rs, dc_interact.rs | présent | |
| Bot interaction line ("X used /cmd") | portal_convert.go `msgInteractionTemplateHTML` | dc_rich.rs::interaction_source | présent | source kept for buttons |
| Webhook and per-server member names | portal_convert.go `addWebhookMeta`, `addMemberMeta` | dc_guild.rs::display | présent | per-server avatar not used |
| System messages: call, member added/removed, rename, icon, pin | portal_convert.go (call), user.go channel updates | dc.rs::system_notice | présent | |
| "Joined the server" (type 7) | portal_convert.go `convertDiscordTextMessage` | — | reste | hidden on purpose in busy servers |
| Edits | portal.go `handleDiscordMessageUpdate` | dc.rs::dispatch MESSAGE_UPDATE | présent | |
| Late link previews not marked "edited"; attachments removed by an edit | portal.go `handleDiscordMessageUpdate` (edit timestamp, attachment map) | dc_parts.rs::update_message | fait | |
| Deletes | portal.go `handleDiscordMessageDelete`, `redactAllParts` | dc_parts.rs::delete_message | présent | all parts since this session |
| Bulk deletes (moderation) | portal.go `handleDiscordMessageDeleteBulk` | dc.rs::dispatch MESSAGE_DELETE_BULK, dc_parts.rs::delete_message | fait | |
| Reactions add/remove (unicode and custom) | portal.go `handleDiscordReaction` | dc.rs::dispatch MESSAGE_REACTION_* | présent | |
| Reactions removed all / per emoji | — | dc.rs::dispatch MESSAGE_REACTION_REMOVE_ALL/EMOJI | présent | Mosaik only |
| Typing | portal.go `handleDiscordTyping` | dc.rs::dispatch TYPING_START | présent | |
| Read on another device (MESSAGE_ACK) | user.go `messageAckHandler` | dc_read.rs::on_ack | présent | |
| Message requests / spam DMs | — | dc.rs::channel_room, accept_request, decline_request | présent | |

## Sending

| Fonction | Chez le pont (fichier) | Chez Mosaik (fichier::fonction) | État | Note |
|---|---|---|---|---|
| Text with markdown, mentions, replies | portal.go `handleMatrixMessage`, formatter.go `parseMatrixHTML` | dc.rs::send_text, dc_guild.rs::to_wire | présent | |
| Emote (/me) | portal.go `handleMatrixMessage` (MsgEmote) | — | impossible | the app has no emote messages |
| Link previews allowed or not | portal.go `parseAllowedLinkPreviews` (SUPPRESS_EMBEDS) | dc.rs::send_text | présent | app setting |
| Files through Discord's upload storage | portal.go `handleMatrixMessage` (ChannelAttachmentCreate) | dc.rs::send_file | présent | |
| Voice messages | — | dc.rs::send_file (flags 8192, waveform) | présent | |
| File as spoiler, alt text | portal.go `handleMatrixMessage` (SPOILER_, description) | — | reste | moteur à faire + interface à faire |
| Reply attached to a file | portal.go `handleMatrixMessage` | — | reste | the app sends no reply with files (all networks) |
| Silent reply (no ping) | portal.go `handleMatrixMessage` (allowed_mentions.replied_user) | — | reste | interface à faire |
| Stickers | portal.go (EventSticker → upload) | dc_interact.rs::send_sticker | présent | real Discord stickers |
| Edits | portal.go `handleMatrixMessage` (ChannelMessageEdit) | dc.rs::edit | présent | |
| Deletes | portal.go `handleMatrixRedaction` | dc.rs::delete | présent | |
| Reactions (unicode, custom) | portal.go `handleMatrixReaction` | dc.rs::react | présent | |
| Read receipts | portal.go `HandleMatrixReadReceipt` | dc.rs::mark_read, flush_acks | présent | bulk ack |
| Typing | portal.go `HandleMatrixTyping` | dc.rs::typing | présent | |
| Actions on any part of a multi-file message | portal.go (DB parts) | dc_parts.rs::message_id (send_text, edit, delete, react, mark_read, load_older) | fait | |
| Readable reasons for refused messages (too large, no permission, can't DM, too long, unknown emoji, captcha) | portal.go `errorToStatusReason`, `restErrorToStatusReason` | dc.rs::refusal | fait | translated in the 5 languages |
| Refuse DMs to strangers before sending | portal.go `handleMatrixMessage` (ForbidDMingStrangers) | — | impossible | bridge option; Discord itself answers 50007 |

## Chats, groups, people

| Fonction | Chez le pont (fichier) | Chez Mosaik (fichier::fonction) | État | Note |
|---|---|---|---|---|
| DMs and group DMs list (READY) | user.go `readyHandler`, `handlePrivateChannel` | dc.rs::ready, channel_room | présent | |
| Group name and icon | portal.go `UpdateName`, `UpdateGroupDMAvatar` | dc.rs::channel_room | présent | |
| Group members added/removed live | user.go `channelRecipientAdd/Remove` | dc_people.rs::on_recipient | fait | |
| Group left or closed elsewhere (CHANNEL_DELETE) | user.go `channelDeleteHandler` | dc_people.rs::on_private_channel_delete | fait | the group stays with its messages, the user marked as left; a closed DM stays |
| Friend nicknames as DM names | user.go `handleRelationshipChange`, `reconstructRelationships` | dc_people.rs::nicknames_from_ready, on_relationship; dc.rs::channel_room | fait | |
| Friends list, open DM, create group | — | dc.rs::friends, open_dm, create_group | présent | |
| Leave group | portal.go `HandleMatrixLeave` | dc.rs::leave_group | présent | |
| User names and pictures | puppet.go `UpdateInfo`, `UpdateAvatar` | dc.rs::profile, avatar_of | présent | |
| Servers, channels, categories, permissions | user.go `handleGuild`, guildportal.go | dc_guild.rs, dc.rs::materialize | présent | |
| Server roles created/changed/deleted live | user.go (GuildRoleCreate/Update/Delete) | dc_people.rs::on_role, dc_guild.rs::role_of | fait | names, colours, permissions |
| Threads as chats | thread.go, user.go `threadListSyncHandler` | dc.rs::dispatch THREAD_* | présent | a thread is its own chat |
| Start a thread from the app | portal.go `startThreadFromMatrix` | — | reste | moteur et interface à faire |
| Mutes, mark unread | user.go `mutePortal` | dc_state.rs | présent | |
| Calls (DM, voice channels) | — | dc_call.rs, dc_voice.rs | présent | Mosaik only |

## History

| Fonction | Chez le pont (fichier) | Chez Mosaik (fichier::fonction) | État | Note |
|---|---|---|---|---|
| Initial history | backfill.go `forwardBackfillInitial` | dc.rs::ready (30 per DM) | présent | |
| Missed messages after reconnect | backfill.go `ForwardBackfillMissed` | dc.rs::catch_up | présent | |
| Older messages on scroll | backfill.go `collectBackfillMessages` | dc.rs::load_older | présent | |

## Matrix-only or server-only

| Fonction | Chez le pont (fichier) | Chez Mosaik | État | Note |
|---|---|---|---|---|
| Matrix spaces for servers / DMs | user.go `GetSpaceRoom`, portal.go `updateSpace` | — | impossible | Matrix spaces; Mosaik has its own server list |
| Guild bridging modes, bridge/unbridge commands | commands.go, user.go `bridgeGuild` | — | impossible | bot commands |
| Relay mode (webhooks) | portal.go `getRelayUserMeta`, commands `fnSetRelay` | — | impossible | Matrix relay |
| Double puppeting | custompuppet.go | — | impossible | Matrix only |
| Provisioning API | provisioning.go | — | impossible | needs a server |
| Direct media / media proxy | directmedia.go, portal.go `serveMediaProxy` | dc.rs::download (renews expired links) | impossible | needs a server; Mosaik downloads directly |
| Encryption of rooms, tombstones, power levels | portal.go | — | impossible | Matrix only |

## Left to do

- "Joined the server" notices (type 7): kept hidden for busy servers; would need a new notice kind in the app.
- Sending a file as a spoiler or with alt text, a reply attached to a file, a silent reply: engine and interface to do (the app's send API has no such options today, for any network).
- Starting a thread from the app: engine and interface to do.
- GIFs play as ordinary videos: the app could loop them without sound (`fi.mau.loop`, `fi.mau.no_audio` are set): interface to do.
- Per-server avatars of members (`member.avatar`): only the global picture is used.
