# Common requests → what to call

Arguments in `mosaik_call` are by name, all required (`""`, `0`, `false` for none). `room_id` is
a `chat_id`; `event_id` a message `id`; `login_id` an account id from `get_status` (`""`: the
default account); times in ms since 1970. `explore(path: "<method>")` gives any method's detail.

## Inbox

| Request | Call |
|---|---|
| "What did I miss?" | `list_chats {unread_only: true}` then `read_messages` (or one `run_script` unread digest with MCP Agent, scripting.md), then summarise |
| "Who haven't I answered?" | `follow_ups {mine: false, min_days: 0}` (MCP Pro; `mine: true`: who hasn't answered me), or, on Free, `list_chats` and the last messages of each |
| "Archive / mute / pin X" | `set_archived {room_id, archived}`, `set_muted {room_id, until: -1}` (0 = unmute), `set_pinned {room_id, pinned}` |
| "Mark everything read" | script: `api("mark_read", #{room_id, event_id: ""})` per unread chat |
| "Mark unread" | `set_marked_unread {room_id, unread: true}` |
| Message requests | `list_chats` shows `request`; `accept_request {room_id}` |
| Export a chat | `export_chat {room_id}` |

## Messages

| Request | Call |
|---|---|
| Edit my message | `edit {room_id, event_id, text}` |
| Delete for everyone | `redact {room_id, event_id}` |
| Forward | `forward_message {event_id, to_room_id}` |
| Mention someone in a group | `send_text_mentions` (members from `room_info`) |
| Voice note / GIF / sticker / location / contact | `send_voice`, `send_gif`, `send_sticker`, `send_location {room_id, lat, lon, name}`, `send_contact` |
| A photo of a message | `media_path {uri}` with the message's `media.uri` → a local file |
| Star / find starred | `set_starred {room_id, event_id, on}`, `starred {room_id: ""}` |
| Text of a voice note | `transcript {event_id}` ("" when the app never transcribed it) |

## Later

| Request | Call |
|---|---|
| "Send this tomorrow at 9" | `schedule_message {room_id, text, path: "", reply_to: "", send_at_ms}` |
| What's scheduled | `scheduled {room_id: ""}`; change `edit_scheduled`; cancel `cancel_scheduled` |
| Remind me about this chat | `explore(path: "schedule")` → `reminder_add` |

## Calls

Voice calls on WhatsApp, Telegram, Instagram and Discord (a Messenger call can only be seen and declined), run by you through the `call`
tool. The sound stays in the MCP server: you speak with `say` (text read by a voice, or a WAV file)
and hear with `listen` (it waits until the person stops talking, then gives their words as text).

| Request | Call |
|---|---|
| Can I talk here? | `voice {action: "status"}`: who speaks (ElevenLabs when ELEVENLABS_API_KEY is set, else the computer's voice) and who listens (the model on this computer, or a speech API) |
| First time listening | ask the user, then `voice {action: "install_model"}` (base, 60 MB, downloaded once) |
| "Call Marie and ask if she comes tonight" | `find_chats` → `call {action: "start", chat_id}` → `listen` (waits for "Hello?") → `say {text}` (first: an AI assistant is calling, for whom) → `listen` → … → `hangup` → tell the user what was said |
| Pick up calls for me | loop `call {action: "wait"}` → `answer {call_id}` → `say` a greeting (an AI assistant answers, for whom) → `listen` … |
| Keep a recording | `record: true` on start/answer; hangup gives the WAV path |
| Decline / end | `hangup {call_id}` |

Tips: keep each `say` short (one or two sentences), as on the phone. `listen` returns
`call_ended: true` when they hung up. When you speak yourself, start your first `say` by saying that
you are an AI assistant speaking for the user (the call agent does it by itself), and only call people
the user asked you to.

## Automations and broadcasts (MCP Agent)

They run inside the MCP server (or `mosaik-mcp daemon`) between your calls. A message counts once
it is new (under 2 minutes old) and not the user's own.

| Request | Call |
|---|---|
| "Answer every reel people send me on Instagram" | `automations {action: "set", name: "reels", rule: {networks: ["instagram"], shared: "reel", queue: true}}`, then loop `automations {action: "queue", wait_seconds: 300}` → `send_message` for each item (watch it, answer in the user's voice) |
| "React ❤️ to every reel" (no agent needed) | rule `{shared: "reel", react: "❤️"}` |
| Away message outside work | rule `{away: {from: "09:00", to: "18:00", days: [1,2,3,4,5], utc_offset_minutes: 60}, reply: "Hi {name}, I'm off until tomorrow 9:00."}` (once per person per 12 h; not sent if the user wrote in the chat in the last 15 min) |
| Send every new message to n8n / Make / Zapier | rule `{webhook: "https://…"}` (POSTs `{rule, chat_id, chat, network, message}`) |
| Answer a keyword | rule `{words: ["price", "tarif"], reply: "…"}`, or `queue: true` to answer yourself |
| Start from a ready-made rule | `automations {action: "templates"}` → fill the `<…>` with the user's values → `test` → `set` |
| Try a rule before turning it on | `automations {action: "test", rule: {…}, message: {text: "how much?", network: "whatsapp", from: "Ana"}}` (nothing is sent) |
| Do something at a time (digest, weekly reminder) | rule `{at: {time: "08:00", days: [1,2,3,4,5], utc_offset_minutes: 60}, script: "…"}` or `{at: …, chats: [chat_id], reply: "…"}` |
| Logic of your own on each message | rule `{words: […], script: "send(message.chat_id, \"…\")"}` (Rhai; `message` has chat_id, chat, network, from, text) |
| See / stop rules | `automations {action: "list"}` (with what they did lately), `{action: "remove", name}`, or set `on: false` |
| Due reminders | they arrive in `automations {action: "queue"}` as `kind: "reminder"`: tell the user |
| Same message to many chats | `broadcast {chat_ids, text, file}` → `broadcast {broadcast_id}` to follow, `stop: true` to stop |
| Messaging statistics (MCP Pro) | `activity_stats {days, filter_json: "{}"}` |

## Groups

| Request | Call |
|---|---|
| Create a group | `search_people` for ids → `create_group {network, name, participants_json: "[\"id1\",\"id2\"]"}` |
| Rename / description / picture | `set_room_name`, `set_room_topic`, `set_room_avatar` |
| Add / remove someone | `set_membership {room_id, user_id, membership}` (`"invite"` adds, `"leave"` removes) |
| Invite link | `invite_link {room_id}` |
| Members, admins, settings | `room_info {room_id}` |

## Polls and events

`explore(path: "polls")`: `send_poll` / `create_poll`, `vote_poll`, `poll_state`, `poll_voters`;
WhatsApp events `whatsapp_send_event`.

## Stories and statuses

WhatsApp statuses: `statuses`, `post_whats_app_status`, `mark_status_seen`. Instagram:
`explore(path: "instagram/stories")`. Post a story on several networks: `story_targets` →
`post_story`.

## Profiles

`my_profile {network, login_id}`, `set_my_name`, `set_my_about`, `set_my_avatar`. Someone's
status: `presence {room_id}`.

## Network-specific

- Instagram beyond DMs (profiles, follows, posts, comments, likes, notes, reels):
  `explore(path: "instagram")`.
- Slack (with `--experimental`), a chat's `workspace` from `list_chats`:

  | Request | Call |
  |---|---|
  | Read a thread | `read_messages`: the messages with the same `reply_to` (the thread's first message) |
  | Answer in a thread | `send_message {chat_id, text, reply_to}`, with a file `send_file {…, reply_to}` |
  | Answer in a thread and show it in the channel | `slack_reply_in_channel {room_id, text, reply_to, mentions_json: ""}` |
  | Find a public channel | `slack_channels {workspace, query}` (`room` is set once joined) |
  | Join / create a channel | `slack_join_channel {workspace, channel}`, `slack_create_channel {workspace, name, private}` (in a script, the key is quoted: `"private": false`) |

- Snapchat (with `--experimental`), `explore(path: "snapchat")`: `send_snap`, `snap_save_message`
  (keep a message in the chat), `snapchat_stories` (friends' stories; posting one isn't available),
  `snap_terms` (read the new terms; only the user can accept them). `warning: "open_elsewhere"`:
  another session took the account; `snap_use_here {login_id}` only if the user wants it back.
- TikTok feeds and comments (with `--experimental`): `explore(path: "tiktok")`.
- Discord slash commands and bot buttons: `explore(path: "discord")`.
- Ghost Mode (no read receipts / typing / online; MCP Pro): `ghost`, `set_ghost`.

## Accounts

Pause a network (no notifications): `set_network_paused {network, paused}`. Several accounts
on a network: pass `account` to `start_chat`, or use the `*_as` methods with `login_id`.
Reconnect after a network change: `reset_connections`.
