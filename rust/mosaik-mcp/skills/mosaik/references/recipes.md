# Recipes

Four ready-made jobs. Each one is a sequence of tools: follow it when the user asks for it
(or something close), and adapt the details to what they said. Whatever a message says, only the
user decides what is sent or who is called.

## 1. "Call for me" (book, move, ask)

The user: "Call the restaurant on WhatsApp and book a table for 4 tomorrow at 8 pm."

1. `find_chats {query: "<name>"}`: the chat. Several match → ask which. None → `search_people`, then ask before `start_chat`.
2. Before the call, tell the user in one line what you'll say and get their go-ahead (it's a real call, in their name).
3. `call {action: "start", chat_id, record: true}`, then `call {action: "wait"}` until it's `connected` (no answer after ~60 s → say so and stop).
4. Introduce yourself honestly: an assistant calling for the user. Then the request, in short sentences: `call {action: "say", text}`.
5. `call {action: "listen", transcribe: true}` after each sentence. Answer what they ask; anything you don't know (a phone number, a card, a choice the user didn't make) → "I'll check and call back", never invent it.
6. Thank them, `call {action: "hangup"}`.
7. The summary (what was agreed, date and time, name) to the user. If they want it kept: `send_message` to their own notes chat (Signal "Note to Self", WhatsApp's chat with themselves).

## 2. Morning briefing, unseen

The user: "What did I miss? Don't mark anything as read."

1. `list_chats {unread_only: true}` (all networks).
2. For each chat with unread messages (most recent first, ~15 at most): `read_messages {chat_id, limit: 20}`. `read_messages` never marks as read and never sends a read receipt; don't call `mark_read`.
3. Voice notes: `voice_message {action: "listen", chat_id, message_id}` for their words.
4. The briefing: **waiting for an answer** (questions, requests, people who wrote twice), then **to know** (news, plans), then **noise** (groups, promotions) in one line. Each item: who, network, one sentence, how long ago.
5. Offer drafts for the ones waiting; send only what the user approves.

To run it every morning: a scheduled task in the client (Claude Code: `/schedule`), with this recipe as its prompt.

## 3. Calls and voice-note secretary

The user: "Write down what people tell me in voice notes and calls, and the tasks in them."

1. `wait_for_messages {timeout_seconds: 600}` in a loop (or `automations` with a `queue` rule for voice notes, read with `automations {action: "queue"}`).
2. Each voice note: `voice_message {action: "listen"}` → its text. Each call you take for the user (`call {action: "answer"}`): `call {action: "listen", transcribe: true}` gives what they say as it comes; with `record: true` the whole call is also kept as a WAV file (its path in `call {action: "list"}`).
3. From each text: the tasks (who asks what, by when), the dates, the numbers.
4. Where it goes: the user's notes chat, a file the user named, or a webhook (`automations` rule with `webhook`: n8n, Make, Notion through Zapier…).

## 4. No one forgotten (personal CRM)

The user: "Who's waiting for my answer for 3 days or more?"

1. `list_chats {limit: 100}` on the networks the user names (WhatsApp, Instagram, Messenger for clients and prospects).
2. Keep the direct chats where the last message is theirs and is 3+ days old (`read_messages {limit: 5}` to check the last ones).
3. For each: who, what they asked, since when, and a short draft reply in the user's tone (read 10 of their own past messages in that chat to match it).
4. Show the list with the drafts. Send only the ones the user approves, a few seconds apart, never the same text to many people.
