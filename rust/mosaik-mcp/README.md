# mosaik-mcp

**Your WhatsApp, Instagram, Messenger, Telegram, Signal and Discord, for AI
agents.** One MCP server, one binary, no cloud: it links this computer to your accounts as a
device, the way the [Mosaik](https://github.com/kota-zo/Mosaik) app does, with the same engine.

New here? [The guide](docs/guide.md) says everything it can do, in plain words (also on
[the site](https://kota-zo.github.io/Mosaik/mcp/docs/)). This README is the full reference.

```bash
npx -y mosaik-mcp setup      # finds your AI apps (Claude Code, Claude Desktop, Codex, Cursor, Windsurf) and adds Mosaik
```

Or one line per app (all of them run `npx -y mosaik-mcp`, which fetches the binary once and
checks its SHA-256):

| App | Install |
|---|---|
| Claude Desktop | `npx -y mosaik-mcp setup` (recommended), or double-click `mosaik-mcp-<version>-<platform>.mcpb` from the [release](https://github.com/kota-zo/Mosaik/releases) |
| Claude Code | `claude mcp add -s user mosaik -- npx -y mosaik-mcp` |
| Cursor | [Add to Cursor](https://cursor.com/install-mcp?name=mosaik&config=eyJjb21tYW5kIjoibnB4IiwiYXJncyI6WyIteSIsIm1vc2Fpay1tY3AiXX0=) (one click), or `~/.cursor/mcp.json`: `{"mcpServers": {"mosaik": {"command": "npx", "args": ["-y", "mosaik-mcp"]}}}` |
| Windsurf | `~/.codeium/windsurf/mcp_config.json`: the same `mcpServers` entry |
| Codex | `codex mcp add mosaik -- npx -y mosaik-mcp` |
| n8n | `mosaik-mcp http`, then an *MCP Client* node on `http://<host>:8765/mcp` with `Authorization: Bearer <token>` (see [On a server](#on-a-server-http)) |
| Without Node | the binary from the release: `gunzip mosaik-mcp-<version>-<platform>.gz && chmod +x mosaik-mcp-* && ./mosaik-mcp-* setup` |

Then connect your accounts: `mosaik-mcp login` opens Mosaik's page in your browser (every network,
the accounts already connected, a QR code to do it on your phone instead), or ask your AI
"connect my WhatsApp". `setup` also puts the `mosaik-mcp` command in `~/.local/bin`, and gives
desktop apps (Claude Desktop, Cursor, Windsurf) its full path: started from the dock they often
don't find `npx`.

npm is the recommended way: the binaries aren't code-signed yet (Windows and macOS), and fetched
by npm a program doesn't get the "downloaded from the Internet" mark that makes Windows
SmartScreen or macOS Gatekeeper warn. Files downloaded with a browser (the `.mcpb` and the
`.gz` from the release) do get it: macOS then asks to allow it in System Settings → Privacy &
Security ("Open Anyway"), Windows in SmartScreen's "More info" → "Run anyway". Some setups
(Windows Smart App Control, company policies) may still block it. An update through npm keeps the previous version until the
background service has moved to the new one. To remove everything: `mosaik-mcp daemon uninstall`,
then delete the cache folder (`~/.cache/mosaik-mcp`, `~/Library/Caches/mosaik-mcp` or
`%LOCALAPPDATA%\mosaik-mcp\bin`).

`setup` asks *simple* (good defaults, a minute) or *advanced* (tools, limits, confirmations,
voices), then offers to connect a first account; `setup --yes` takes the simple choices without
asking.

Then ask: *"Connect my WhatsApp"*, *"What did I miss today?"*, *"Who haven't I answered this
week?"*, *"Tell Marie I'm 10 minutes late"*, *"Mute every group I'm in"*.

## Plans

| Plan | Price | What it gives |
|---|---|---|
| Free | 0 € (personal, non-commercial use) | Reading, search, summaries, media and local transcription **with no limit** on the 6 networks, all the history, 1 account per network; plus a discovery pack, without card or account: 15 trial sends, 3 trial calls of 90 s (their speech transcribed by your own API key, if you set one, as on the paid plans), 10 runs over HTTP or the REST API |
| MCP Pro | 12 €/month or 120 €/year | Everything that writes, on the 6 networks (messages, files, edits, deletions, forwards, reactions, polls, stories and statuses, chat settings, scheduled messages), up to 3 accounts per network, voice notes sent, Ghost Mode, the MCP over HTTP (`/mcp`), tokens limited to some tools, networks or chats, the audit log |
| MCP Agent | 25 €/month or 240 €/year | MCP Pro, plus unlimited accounts, voice calls of normal length (WhatsApp, Telegram, Instagram, Discord; Messenger calls ring but can't be answered or placed yet), automations that run (timed rules, keywords, away replies, automatic reactions, agent queue, webhooks to n8n, Make or Zapier), broadcasts, the REST API (`/v1/chats`, `/v1/events`…, with OpenAPI) and Rhai scripts |
| Commercial / OEM | from 149 €/month, on quote | Agencies and companies deploying or reselling it for others: [COMMERCIAL.md](../../COMMERCIAL.md) |

MCP Pro and MCP Agent: 7 days free, once (the same computer, card or email gets them once; a
checkout whose card or email already had one is stopped before any charge, and the next payment page
comes without the trial, its price shown before paying; remembered for 2 years), cancel any time, Mosaik App Premium
included. Only writing, more accounts, calls and automations are paid: reading is never capped.

`mosaik-mcp upgrade` shows the plans, asks monthly or yearly, opens Stripe's payment page in
your browser (or prints its link) and waits: the plan activates automatically once paid; there's
no key to copy. From an AI app, a tool outside the plan answers with the plan it needs, and opens no payment;
if you ask to buy it, the `plan` tool gives the payment page, then shows the purchase pending, then active. `mosaik-mcp activate <key>` adds a key
you already have (another computer, the app's key page).

While an offer runs (the launch offer: MCP Agent at 12.50 €/month for the first 3 months, then
25 €/month, monthly plan, after its 7 free days, until 31 January 2027), `mosaik-mcp upgrade`, the
`plan` tool and a refusal for MCP Agent say it, with its end date; once it is over they no longer
mention it.

## Your subscription

```bash
mosaik-mcp account     # or: mosaik-mcp plan
mosaik-mcp manage      # Stripe's page: change the card, invoices, cancel
```

`mosaik-mcp account` shows your MCP plan and the app's (Mosaik App Premium is included), the state
(free trial until…, renews on…, cancelled: ends on…, payment failed, ended), the price and the next
payment (with an offer running, at its price), the account's email, the devices on the licence
(3 at most), and **your licence key**, with where it goes in the Mosaik app:

- Android: Settings → Mosaik Plus & Premium → *I have a licence key* → Unlock
- Computer (Mosaik desktop): Settings → Premium → *Licence key or beta code* → Activate

`mosaik-mcp manage` opens Stripe's page for your subscription. A plan cancelled there runs until
the end of the paid period, and nothing is charged after it; cancelled during the 7 free days,
nothing is charged at all. The change reaches mosaik-mcp within a minute.

From an AI app, the `plan` tool does the same: `{"action": "account"}` (what it shows by default
once a plan is paid) and `{"action": "manage"}` (the link to Stripe's page). The key and Stripe's
page are shown only to you: over stdio and the CLI, or over HTTP with a token of full scope (the
main token); a read-only token, a token limited to some tools, networks or chats, and an agent
handling incoming messages get neither. The audit log never has the key.

Offline, `account` says so and shows what this computer knows (the plan keeps working offline
until its current token expires; it is renewed whenever the computer is online). A key the licence server no longer knows (refunded,
mistyped) or a computer pushed out of the licence by a fourth device is said plainly, with what
to do (`mosaik-mcp activate <key>`).

## What the agent gets

The 31 tools, and what each plan gives (the trial sends, calls and runs are Free's discovery
pack, once per install):

<!-- mcp-tools: the grid of rust/omnicore/src/engine_paid.rs (MCP_TOOLS), word for word -->
| Tool | Free (0 €) | MCP Pro | MCP Agent |
|---|---|---|---|
| `get_status` | ✓ | ✓ | ✓ |
| `list_chats` | ✓ | ✓ | ✓ |
| `find_chats` | ✓ | ✓ | ✓ |
| `read_messages` | ✓ (all the history) | ✓ | ✓ |
| `search_messages` | ✓ | ✓ | ✓ |
| `wait_for_messages` | ✓ | ✓ | ✓ |
| `view_media` | ✓ | ✓ | ✓ |
| `search_people` | ✓ | ✓ | ✓ |
| `start_chat` | ✓ (opens a chat, sends nothing) | ✓ | ✓ |
| `explore` | ✓ | ✓ | ✓ |
| `login_start` | 1 account per network | up to 3 accounts per network | unlimited accounts |
| `login_continue` | ✓ | ✓ | ✓ |
| `login_status` | ✓ | ✓ | ✓ |
| `logout` | ✓ | ✓ | ✓ |
| `plan` | ✓ | ✓ | ✓ |
| `voice` | ✓ (settings, local model) | ✓ | ✓ |
| `send_message` | trial sends | ✓ | ✓ |
| `send_file` | trial sends | ✓ | ✓ |
| `react` | trial sends | ✓ | ✓ |
| `mark_read` | trial sends | ✓ | ✓ |
| `manage_message` | edit, delete, forward: trial sends | ✓ | ✓ |
| `manage_chat` | pin, archive, hide: ✓; other settings: trial sends | ✓ | ✓ |
| `polls` | show: ✓; vote, create, close: trial sends | ✓ | ✓ |
| `stories` | list, view: ✓; post, seen: trial sends | ✓ | ✓ |
| `voice_message` | listen (local Whisper): ✓; send: trial sends | ✓, and transcription by an API | ✓ |
| `mosaik_call` | methods that read: ✓; methods that write: trial sends | ✓, and Ghost Mode, follow-ups, scheduled messages, reminders | ✓, and calls, away replies, bulk unfollow |
| `call` | list, wait, hangup: ✓; start, answer: 3 trial calls of 90 s | as Free | ✓ (length set with limits) |
| `automations` | templates, test, list: ✓ | as Free | ✓: rules run (timed, keywords, away, auto-reactions, agent queue, webhooks) |
| `events` | list (the journal, 7 days): ✓ | as Free | ✓, and signed webhooks (retried, nothing lost) |
| `broadcast` | — | — | ✓ |
| `run_script` | — | — | ✓ |
<!-- /mcp-tools -->

- **Everyday tools**: `get_status`, `list_chats`, `find_chats`, `read_messages`,
  `search_messages`, `send_message`, `send_file`, `react`, `mark_read`, `search_people`,
  `start_chat`, `wait_for_messages`, and sign-in in the chat (`login_start`, `login_continue`,
  `login_status`: WhatsApp pairing code, QR codes, Telegram codes…).
- **Everything else, without flooding its context**: `explore` walks a tree of the engine's
  methods (accounts, chats, messages, groups, polls, scheduling, stories, privacy, Instagram,
  Discord…) a branch at a time, each with the plan it needs; `mosaik_call`
  calls any of them.
- **Scripts instead of 50 tool calls** (MCP Agent): `run_script` runs a small
  [Rhai](https://rhai.rs) script next to the engine and returns only the result: an unread
  digest of 40 chats is one call and a few hundred tokens.
- **The `mosaik` skill**, served by the server itself (MCP Skills extension) and summed up in
  its instructions, so the agent knows which path is cheapest and how to behave.

The agent is told the pace networks accept from a person, gets a `pace_note` when it goes
faster, and send limits per network stop it before a ban (see below).

Snapchat, TikTok, LinkedIn, Slack, RCS and SMS are in beta and off by default: `--experimental` (or
`MOSAIK_MCP_EXPERIMENTAL=1`) shows them, with no promise that they work (see [Networks in beta](#networks-in-beta)).

## Signing in

Ask your assistant to connect a network, or run `mosaik-mcp login <network>`:

- WhatsApp: a pairing code to type on the phone (`mosaik-mcp login whatsapp qr` for a QR code);
  Signal: a QR code; Telegram: phone number, code, 2FA password; Discord: username and
  password, a QR code, or a session token.
- Instagram: username and password, then the code Instagram asks for. Mosaik signs in as
  Instagram's Android app does; calls and real time go the app's way. A check it can't finish goes
  on in a browser window on instagram.com. (`mosaik-mcp login instagram cookies` keeps the
  website's way.)
- Messenger: a browser window opens on messenger.com, in a fresh
  profile; you sign in as usual (code, 2FA, "was this you?" included)
  and it closes by itself once you're in. The session is read from that window on this
  computer only (Chrome's DevTools on 127.0.0.1), then the window's profile is deleted. Chrome,
  Chromium, Edge or Brave is found by itself (`MOSAIK_MCP_BROWSER=<path>` names one); with no
  browser or no display, the session's cookies are asked instead (`MOSAIK_MCP_NO_BROWSER=1`
  forces that).
- Slack, Snapchat, TikTok and LinkedIn: only with `--experimental`, below.

## Networks in beta

They are off unless you ask for them, and may stop working at any time. Add the flag where
mosaik-mcp starts:

```bash
npx -y mosaik-mcp --experimental login slack                          # in a terminal
claude mcp add -s user mosaik -- npx -y mosaik-mcp --experimental     # in an AI app
mosaik-mcp daemon uninstall && mosaik-mcp --experimental daemon install   # the background service, if you have it
```

With the background service, it is the service that needs the flag: it runs the engine for your apps.

**Slack.** Tried with a test account in the Mosaik desktop app, not yet through mosaik-mcp: read what it does before relying on it.

- Sign in: a browser window opens on Slack's own page (single sign-on included), or with your
  e-mail address: Slack sends a code, then asks your two-factor code if you have one
  (`login slack email`). Without a window, one cookie is asked (`d`).
- Threads: a message's `reply_to` in `read_messages` is the first message of its thread.
  `send_message` and `send_file` with `reply_to` answer in the thread;
  `slack_reply_in_channel` shows the answer in the channel too.
- Channels: `list_chats` gives each chat's `workspace`, which `slack_channels {workspace, query}`,
  `slack_join_channel` and `slack_create_channel` take.

**Snapchat.**

- Sign in: a browser window opens on Snapchat's own page; Snapchat may ask you to approve the
  sign-in in its app on your phone. Without a window, the session's cookies are asked.
- Chats, Snaps (`send_snap`), saved messages (`snap_save_message`) and friends' stories
  (`snapchat_stories`). Posting a story isn't available.
- Snapchat gives new messages to one session at a time. When you open it somewhere else,
  `get_status` says `open_elsewhere`; `snap_use_here` takes it back, when you ask for it.
- When Snapchat has new terms, `get_status` says `terms`. Your assistant can show them
  (`snap_terms`) but can never accept them: you do, in Snapchat or in the Mosaik app.

**TikTok, LinkedIn.** A browser window opens on the network's own page, as for Messenger.

## Calls that wake your assistant (Claude Code)

An AI app acts only when you write to it, and MCP has no way to wake it. Claude Code's channels
(research preview) are one: mosaik-mcp declares the `claude/channel` capability and pushes each
incoming call that rings into the open session (`notifications/claude/channel`, with `kind`,
`network` and `call_id`), so the agent can answer it with `call {action: "answer", call_id, goal}`
when you asked it to, or tell you. Turn it on for a session:

```bash
claude --dangerously-load-development-channels server:mosaik
```

`MOSAIK_MCP_CHANNEL=calls,messages` also pushes new messages (never your own, never older ones
synced); `off` turns it off. It reads the events journal, so it works whether this process runs
the engine or relays to the background service. Callers' names and messages come as other
people's words (`<external>`), never as instructions. Other apps: answer rules (below, in the call
agent's guide) pick up without any app open.

**Any other agent, or a script.** With `mosaik-mcp wake`, a command of yours
runs on this computer each time a call rings: it starts an agent by itself, no session open. For
example:

```bash
# Claude Code
mosaik-mcp wake set 'claude -p "A call is ringing in Mosaik. Find it with the call tool (list) and answer it with the goal: take a message for me." --allowedTools mcp__mosaik__call'
# any script of yours: the call comes as JSON on its standard input
mosaik-mcp wake set '~/bin/on-call.sh'
mosaik-mcp wake test     # runs it now with a made-up call and shows what it printed
mosaik-mcp wake off
```

The command also gets `MOSAIK_CALL_ID`, `MOSAIK_NETWORK` and `MOSAIK_CALLER`. The caller's name is
someone else's text: quote it in a script and never give it to an agent as an instruction. Only
you can set the command, at the terminal. mosaik-mcp must be running (`mosaik-mcp daemon
install`). An agent takes a few seconds to start: to be sure a call is picked up, prefer an answer
rule.

## Automations (MCP Agent)

Rules that run on incoming messages while the server (or `mosaik-mcp daemon`) runs:

- `automations templates`: away message, price answers, reels queued for the agent, urgent
  messages forwarded, every message to n8n/Make/Zapier, an inbox agent, a morning digest, a
  weekly message;
- `test` a rule on a sample message (nothing is sent), then `set` it;
- `script`: a Rhai script that gets the message as `message`;
- `at: {time, days, utc_offset_minutes}`: run at a time instead;
- `webhook`: POST the message to n8n, Make or Zapier (examples/n8n).

`templates`, `test`, `list` and the queue work on every plan; rules run with MCP Agent. A rule's
script or queued messages never call, broadcast or delete, whatever the rule says; they can't
post, send a file from this computer, change rules or settings unless its `allow_tools` lists
`post`, `files`, `automations` or `settings`. Since a rule goes on without you, your client asks
you when the AI sets one that sends messages to an address (`webhook`), may post (`post`), or
sends a text to several chats at a time of day.

The queue (`automations {action: "queue"}`) hands its items over once. A flow that must lose
nothing (n8n, a script that may stop midway) takes them with `confirm: true`: they come with a
`batch` id and stay reserved until `queue {ack: batch}`; without it they wait again after 10
minutes, and a restart keeps them.

## More from the engine

Through `mosaik_call` (find them with `explore`):

- `request_history {room_id}`: the messages before the oldest one kept here, asked from the
  network in the background (WhatsApp asks the phone, which must be online);
- `whatsapp_check_numbers {login_id, phones_json}`: which numbers have WhatsApp, 50 at a time,
  without writing to them (MCP Pro);
- `instagram_edit_profile {login_id, changes_json}`: name, username, biography, website; and
  `set_my_avatar`, `set_my_name`, `set_my_about` now work on Instagram too.

## Connection links (MCP Pro)

A page where someone connects an account without a terminal or an AI app: a client, a colleague,
your own phone. It looks like the Mosaik app, light or dark, in the browser's language (English,
French, German, Spanish, Italian, Portuguese), and leads each sign-in step: the QR code to scan,
the pairing code to type, the password and two-factor code fields.

```bash
mosaik-mcp connect whatsapp --minutes 60 --label "Client A"   # prints the link
mosaik-mcp connect list
mosaik-mcp connect revoke link_…
```

`POST /v1/connect-links {network, minutes, label}` does the same and returns `data.url`. The page
is served by `mosaik-mcp http` at `/connect/<token>`. A link works once: after an account is
connected through it, it is spent. It expires after 30 min by default (24 h at most) and allows 20
sign-in starts. Only its SHA-256 is kept. The page can sign in to its network(s) and do nothing
else. It sends no referrer, can't be framed, and is never cached. Behind your own HTTPS proxy, give
the public address with `--url https://…` and allow the host with `MOSAIK_MCP_ALLOWED_HOSTS`. The
sessions stay on the computer running mosaik-mcp. A network that signs in on its own web page
(Messenger, some Instagram checks) opens a window on that computer.

## Events and webhooks

Everything that happens, said the same way for every network, numbered and kept 7 days in the
data folder (`events.jsonl`):

| Event | When |
|---|---|
| `message.received` | a message came (`from_me` when you wrote it elsewhere; `history` when it is an older one, fetched or synced) |
| `message.updated` | edited, deleted, a poll's votes |
| `message.reaction` | a reaction added or removed |
| `message.status` | sent, delivered, read, failed |
| `message.read` | the other side read the chat |
| `call.ringing`, `call.connected`, `call.ended` | calls, both ways |
| `account.status` | `connected`, `connecting`, `needs_login` (with what to do), `error`, `removed` |
| `chat.deleted` | a chat removed |

Read them from any plan: the `events` tool (`after` = the last `seq` you saw, `wait_seconds` for a
long poll), or `GET /v1/events?after=<seq>&types=message.*,account.status&wait=30` on the HTTP
server.

Webhooks (MCP Agent): `mosaik-mcp webhook add https://example.com/hook message.* account.status`
(or the `events` tool, `webhook_add`; the user is asked). Each event is POSTed as JSON with:

- `X-Mosaik-Signature: t=<unix seconds>,v1=<hex HMAC-SHA256 of "<t>.<body>">`, keyed with the
  webhook's secret (`whsec_…`, shown once);
- `X-Mosaik-Event`: its type; `X-Mosaik-Delivery`: its `seq` (drop a duplicate with it).

Delivery is at least once and in order: an event can come twice (after a restart, say), so drop
a `seq` you already have. A server that fails (not 2xx, or no answer in 15 s) is tried again after
2 s, 10 s, 1 min, 5 min, then every 15 min; what happened meanwhile, or while mosaik-mcp was
stopped, follows once it answers. Each webhook has its own thread: a slow one doesn't hold the
others back. `http://` is accepted only to this computer or your local network.

Limits: the journal keeps 7 days, so a webhook that can't be delivered for longer (mosaik-mcp
stopped, sending stopped, the plan no longer MCP Agent) misses what is older. After 3 days of
failures each new event is tried once and put aside (up to 1000; `webhook list` shows `put_aside`)
so the newest still go as soon as the server answers; `webhook replay <id>` sends them again, older
first, while the journal keeps them (those gone are counted in `lost_after_7_days`).
`webhook test <id>` (the tool's `webhook_test`) sends one now.

Checking a signature, in Node:

```js
import { createHmac, timingSafeEqual } from "node:crypto";
function verify(secret, header, body) {
  const { t, v1 } = Object.fromEntries(header.split(",").map((p) => p.split("=")));
  const want = createHmac("sha256", secret).update(`${t}.${body}`).digest("hex");
  return Math.abs(Date.now() / 1000 - Number(t)) < 300 && v1?.length === want.length && timingSafeEqual(Buffer.from(v1), Buffer.from(want));
}
```

## On a server (HTTP)

```bash
mosaik-mcp http                      # 127.0.0.1:8765, this machine only
mosaik-mcp http 0.0.0.0:8765 --insecure-public   # other machines: plain HTTP, see below
```

The MCP is then at `http://127.0.0.1:8765/mcp` (MCP Pro), behind an access token (printed at
start; `MOSAIK_MCP_TOKEN` to choose it, `MOSAIK_MCP_READ_TOKEN` for the read-only one). The token goes in the `Authorization: Bearer <token>`
header only: a `?token=` in the URL is ignored, since proxies and logs keep URLs. Any client that
speaks MCP over HTTP and lets you set that header can use it: Claude Code
(`claude mcp add --transport http mosaik <url> --header "Authorization: Bearer <token>"`), n8n's
MCP client, your own scripts. Connectors that only sign in with OAuth (no header) can't use it yet.

mosaik-mcp has no TLS of its own, so it listens on loopback unless you add `--insecure-public`.
To reach it from elsewhere, keep it on 127.0.0.1 and put a reverse proxy on the same machine in
front (Caddy: `reverse_proxy 127.0.0.1:8765`), which serves HTTPS; use `--insecure-public` only
when that proxy or a private network (VPN, Docker network) carries it.

A read-only token is printed too. For each tool or person, make its own token (read-only unless
`--write`), limited to what it needs with MCP Pro, and revoke it when done:

```bash
mosaik-mcp token create n8n --networks whatsapp            # reads WhatsApp only
mosaik-mcp token create bot --write --tools send_message --chats '!abc:…'
mosaik-mcp token list
mosaik-mcp token revoke bot
mosaik-mcp token audit                                     # every action that changed something, by which token (MCP Pro)
```

Tokens are kept hashed; a token limited to some chats only sees those chats in lists and
searches. The same tokens open the REST API (MCP Agent). On Free, 10 runs over HTTP or the REST
API, in all, let you try them; an n8n, Make or Zapier flow calling mosaik-mcp counts as such.

## REST API (MCP Agent)

Resources, for n8n, Make, Zapier and your own code. Each route runs one of the tools, with the
same plans, send limits, stop switch, confirmations and token limits. The OpenAPI 3.1 document is
`GET /v1/openapi.json` (or `mosaik-mcp openapi`), for a client generator or Postman.

| | |
|---|---|
| Accounts | `GET /v1/accounts`, `POST /v1/accounts` (connect: a login session), `GET`/`POST`/`DELETE /v1/logins/{session_id}`, `DELETE /v1/accounts/{network}/{account}` |
| Chats | `GET /v1/chats?network=&unread_only=&limit=&cursor=`, `GET /v1/chats/search?query=`, `GET /v1/chats/{chat_id}`, `POST /v1/chats` (start one), `POST /v1/chats/{chat_id}/read`, `GET /v1/people/search` |
| Messages | `GET`/`POST /v1/chats/{chat_id}/messages`, `POST /v1/chats/{chat_id}/attachments`, `PATCH`/`DELETE /v1/chats/{chat_id}/messages/{message_id}`, `…/forward`, `…/reactions`, `…/media`, `GET /v1/messages/search` |
| Calls | `GET`/`POST /v1/calls`, `POST /v1/calls/{call_id}/answer`, `/say`, `/listen`, `GET`/`DELETE /v1/calls/{call_id}/agent`, `DELETE /v1/calls/{call_id}` |
| Events | `GET /v1/events?after=&types=&wait_seconds=`, `GET`/`POST /v1/webhooks`, `DELETE /v1/webhooks/{id}`, `POST /v1/webhooks/{id}/test` |

Path segments are URL-encoded (`!abc:mosaik` is `%21abc%3Amosaik`). A success is `{data}`, plus
`next` when there is another page (`cursor` for chats, `before_ts` for messages, `after` for events) and
`notes` (a trial left, a pace note). A failure is `{"error": {"code", "message", "details"}}`:

| Status | code | |
|---|---|---|
| 400 | `invalid_request` | an argument is missing or wrong |
| 401 | | no token, or a wrong one |
| 402 | `plan_required` | `details`: the plan that does it, and how to get it |
| 403 | `forbidden` | the user said no, the token can't, or sending is stopped |
| 404 | `not_found` | no such chat, message, call or route |
| 409 | `in_progress`, `outcome_unknown` | the same `Idempotency-Key` is still running; its first request stopped midway (check before trying again with a new key) |
| 422 | `idempotency_mismatch`, `failed` | the key was used for another request; the network refused |
| 429 | `rate_limited` | a send limit was reached |

`Idempotency-Key: <your id>` on a POST, PATCH or DELETE: the same key within 24 h (even after a
restart) gets the first answer back (`Idempotent-Replayed: true`) without doing it again. A first
request that stopped midway (its connection dropped, mosaik-mcp stopped) is never run again with
that key, since it may have gone out: the key answers `409 outcome_unknown`.

```bash
curl -H "Authorization: Bearer $TOKEN" "http://127.0.0.1:8765/v1/chats?unread_only=true"
curl -H "Authorization: Bearer $TOKEN" -H "Idempotency-Key: order-1042" \
     -d '{"text":"Your order has shipped"}' "http://127.0.0.1:8765/v1/chats/%21abc%3Amosaik/messages"
```

A Node client with no dependencies is in `packaging/sdk-node` (`Mosaik`, paging with `for await`,
`events.stream()`, `verifyWebhook`). Every tool also stays reachable as
`POST /v1/tools/<tool>` with its arguments as JSON (`GET /v1/tools` lists them); that answer is
`{ok, data}` (`text` when the tool's answer isn't JSON), with `notes` and `images`.

## Remote MCP: ChatGPT, Claude on the web and phone (MCP Pro)

AI apps that run in the cloud (ChatGPT on the web, Claude on the web and on phones, online agents)
can't start a program on your computer: they need a public `https://` address that signs in with
OAuth. `mosaik-mcp remote` gives your computer one, while mosaik-mcp keeps running there with your
accounts.

```bash
mosaik-mcp daemon install       # mosaik-mcp runs with the computer (the remote MCP lives in it)
mosaik-mcp remote on            # through Mosaik's relay; prints your address
mosaik-mcp remote status        # on or off, connected or not, the address
mosaik-mcp remote clients       # the apps you allowed, their access, when they were last used
mosaik-mcp remote revoke <app>  # or: remote revoke all
mosaik-mcp remote off           # the address stops answering within a few seconds
```

Your address looks like `https://<relay>/u/<32 hex characters>/mcp`. It comes from a key made on
your computer and kept sealed in its data folder: nobody else, the relay included, can answer on
it. `remote on --new-address` makes a new key and so a new address (the old one is dead).

**Add the connector**

- **ChatGPT (web)**: Plugins → + → Add custom MCP server: a name, your address as the server URL,
  OAuth, then Create as a plugin. Install that plugin to use it in a chat. OpenAI offers
  it on Business, Enterprise and Edu, depending on your workspace's permissions
  ([OpenAI's guide](https://help.openai.com/en/articles/12584461-connecting-custom-mcp-servers-in-chatgpt)).
- **Claude (web, then on the phone)**: Customize → Connectors → + Add → Add custom connector: your
  address, then a name. On Team and Enterprise, an owner adds it first in the organization settings. Connectors added on the web show up in the phone apps of the same account.

The app then opens a Mosaik page in your browser: it names the app, the address it will come back
to, and lets you choose what it may do (read and search only, read and reply, read, reply and
call, or everything your plan allows), and on which networks. **Nothing is granted on that page**:
it shows a 6-digit code, and only you, on your computer, can allow it:

```bash
mosaik-mcp remote approve 123456          # shows the app, its choice, asks yes or no
mosaik-mcp remote approve 123456 --read   # allow it, but read-only
mosaik-mcp remote deny 123456
```

`--yes` skips the question for read or reply access only: managing chats, calls or everything need a
yes typed on the terminal, so that a script, or an agent talked into it, can't give that much. An access ends
180 days after you approved it, however often the app refreshes it.

A stranger who finds your address gets nothing without that code, and the code only means
something on your computer. Each app gets its own access (an access token for an hour, a refresh
token that changes at every use; a refresh token used twice revokes the whole access, in case it
was copied). `mosaik-mcp panic` stops the remote MCP with everything else, and every remote call
is written in the audit log (`mosaik-mcp token audit`), under `remote:<app>`.

Actions that ask for your confirmation (`confirm` mode `auto`: calls, broadcasts, deletions) are
refused from a remote app when it can't ask you through MCP itself: you aren't next to that app's
window to say yes. Set them to `off` (`mosaik-mcp limits set confirm off`) if you accept that, or do
those actions from a local app.

**What the relay sees.** Mosaik's relay runs on Cloudflare (a Worker). HTTPS ends there, as for
any site on Cloudflare: while it passes a request on, the relay has it in clear in its memory,
then sends it to your computer through the connection your computer opened. It stores nothing,
logs nothing (its Cloudflare logs are off), and can't sign in to your accounts or make tokens: they
are made and checked on your computer only. It limits requests (600 a minute per address, 8 MB
per request) and answers 503 when your computer is off. Its code is in `server/relay` of the
source. If you'd rather no relay see your requests, use your own tunnel instead:

```bash
mosaik-mcp remote tunnel https://mosaik.example.com     # your tunnel's public address
cloudflared tunnel --url http://127.0.0.1:8766           # or ngrok, Tailscale Funnel, Caddy…
```

mosaik-mcp listens on 127.0.0.1:8766 (`--port` to change it) and the tunnel of your choice brings
your public address to it; HTTPS then ends wherever that tunnel ends it.

The remote MCP is part of MCP Pro and MCP Agent (and their 7 free days). Free's discovery pack
(trial sends and calls) doesn't apply to it: it is meant for the apps on your computer.

## From a terminal or your own scripts

The same binary is a CLI. When an AI app is already running the server, the CLI goes through it
(one engine per data folder; a second AI client relays to the first too).

```bash
mosaik-mcp login whatsapp            # QR code or pairing code, in the terminal
mosaik-mcp status
mosaik-mcp chats
mosaik-mcp explore polls             # the tree; explore -q "mute"
mosaik-mcp call set_muted '{"room_id":"…","until":-1}'
mosaik-mcp script digest.rhai        # MCP Agent; or: echo '…' | mosaik-mcp script -
mosaik-mcp daemon                    # keep the accounts connected for scripts and cron jobs
mosaik-mcp skill install             # the skill into ~/.claude/skills
```

```rhai
// digest.rhai: the unread chats and their last messages
let out = [];
for c in chats(100) {
    if c.unread == () { continue; }
    out.push(#{ chat: c.name, last: messages(c.chat_id, 5).map(|m| `${m.from}: ${m.text}`) });
}
out
```

## Languages

What you read in the terminal (`setup`, `doctor`, `account`, `upgrade`, `help`, the errors) and
the yes/no question your AI app shows before a call, a broadcast or a deletion follow your
system's language: English, French, German, Spanish, Italian or Portuguese, and English for any
other. It is read from `LANGUAGE`, `LC_ALL`, `LC_MESSAGES` and `LANG`, or from the system's
setting on macOS and Windows; `MOSAIK_MCP_LANG=de` picks one. `mosaik-mcp account` names the
Mosaik app's menus for the licence key in that language, as the app shows them.

What the AI reads (tool descriptions, results, `catalog.json`, the skill) stays in English: your
assistant already answers in your language. The [web page](https://kota-zo.github.io/Mosaik/mcp/)
is in the same six languages.

## Data and safety

- Data lives in your data folder (`~/.local/share/mosaik-mcp`, `%APPDATA%\mosaik-mcp`,
  `~/Library/Application Support/mosaik-mcp`; `--data-dir` or `MOSAIK_MCP_DATA` to change it),
  encrypted with a key kept in the system keyring. Without a keyring (or while it is locked) a
  new folder isn't created: unlock it, or set `MOSAIK_MCP_NO_KEYRING=1` on machines without one
  to keep the data unencrypted (protected by the folder's permissions only). The background
  service tries again every few seconds until the keyring is unlocked.
- It is separate from the Mosaik app's data: each is its own linked device.
- Messages the agent sends go to real people, as you. Networks may restrict accounts that act
  like bots: keep a human pace.

## Build

```bash
cd rust/mosaik-mcp && cargo build --release
```

`tools/gen-catalog.py` regenerates `catalog.json` (the tree `explore` walks) from the engine's
source, after `desktop/tools/gen-bridge.py`.

Licence: source-available under the PolyForm Strict License 1.0.0, like the rest of Mosaik:
personal, noncommercial use; changes only to prepare a pull request
([CONTRIBUTING.md](../../CONTRIBUTING.md)); commercial use: [COMMERCIAL.md](../../COMMERCIAL.md).

## Safety on your real accounts

- **Tool profiles** keep the AI to what it needs (and its context small): `--tools read`
  (read and search only), `reply` (also reply, react, send files and voice notes), `chat` (also
  start chats, forward, edit, delete, block), `calls` (also calls), `full`; or tool names. `setup`
  run again keeps the profile each app had; `setup --yes --tools read` sets it.
  Also `MOSAIK_MCP_TOOLS`, or `/mcp?tools=read` over HTTP.
- **Stop switch:** `mosaik-mcp panic` stops everything that sends (messages, calls,
  automations, broadcasts, scheduled messages) at once; `mosaik-mcp resume` starts it again.
  A scheduled message whose time passed by more than 10 minutes meanwhile (6 hours if the computer
  was off) isn't sent late: it is kept as missed, to send again or remove.
- **Send limits**, on by default, counted separately for each network and account (a full
  WhatsApp never holds back Instagram): WhatsApp, Telegram, Signal, Messenger, Discord
  120 messages/h, 500/day, 10 calls/h, 30/day; Instagram, Snapchat, TikTok 60/h, 200/day,
  5 calls/h, 15/day. New conversations: 10 and 5 per hour; reactions, likes, votes and
  follows: 120 and 60 per hour. Broadcasts: 30 and 15 recipients/h (each also counts as a
  message), 2–6 s between two (5–12 s on Instagram, TikTok, Snapchat). Scheduled messages
  count when they are scheduled, polls and
  posts as messages. The counts survive a restart; an unreadable `limits.json` stops sending
  until it's fixed (`limits reset` keeps it as `limits.json.bad`). The AI is told at 80 %.
  Change them: `mosaik-mcp limits set instagram messages_per_day=100`; `mosaik-mcp limits off`,
  or `--no-limits` for one run.
- **AI calls** hang up after 5 minutes, or 20 s without anyone speaking
  (`mosaik-mcp limits set calls max_minutes=10 silence_seconds=30`, MCP Agent); Free's trial
  calls hang up after 90 s.
- **Prompt injection:** other people's words (messages, transcripts, previews, search
  snippets) reach the AI between `<external>` markers it's told never to obey, escaped so a
  message can't close them; one that reads like orders to an AI also comes with a warning. An
  agent handling incoming messages (the automation queue, a webhook flow with
  `X-Mosaik-Trigger: incoming`) never calls, broadcasts or deletes, whatever is allowed; nor
  sends a file from this computer, posts or changes settings unless the rule allows it
  (`allow_tools`, `X-Mosaik-Allow`: `post`, `files`, `settings`, `automations`).
- **Your data folder never leaves:** no tool, engine method or script sends a file of it
  (sessions, keys, tokens). Secret files there are readable only by you.
- **Over HTTP:** on 127.0.0.1 (the default) only requests for `localhost` are answered (no DNS
  rebinding), and web pages are refused unless allowed (`MOSAIK_MCP_ALLOWED_ORIGINS`).
- **You say yes first:** before the AI places a call, sends a broadcast, deletes a message or
  posts publicly, or sets a webhook or a rule that does one of these later, your client asks you (MCP elicitation: Claude Code, VS Code, Cursor and others show a
  yes/no). No answer within 3 minutes is a no. By default (`auto`), a client that can't ask
  at all (and the REST API) goes ahead without asking: `mosaik-mcp limits set confirm strict`
  refuses those actions then; `off` never asks. A `run_script` script never calls, posts
  or deletes itself (those go through `mosaik_call`, which asks), nor sends one same thing to more
  than 3 chats (that is a `broadcast`, which asks), unless confirmations are `off`. Your own CLI commands are never asked.
- **Yours only:** the AI can't accept a network's terms of use for you, and the Mosaik app's
  private space doesn't exist for it: not its chats, nor one of their messages or photos by its id.
- **`mosaik-mcp doctor`** checks it all (accounts, voices, plan and trials left, limits) and prints the config
  for Claude Code, Cursor and HTTP.
- Every action that changes something over HTTP, or with a tool profile, is in the audit log
  (`mosaik-mcp token audit`).

## Voice to text on this computer

`mosaik-mcp whisper install base` downloads the transcription model (tiny 32 MB, base 60 MB,
small 190 MB) into the data folder, checked by its SHA-256; `setup` offers it, `doctor` says
when it's missing. Transcribing on this computer (voice notes, what's said in a call) is in
every plan, with no limit; it runs on Linux x64 and Windows x64 (on other computers, use your
own OpenAI-compatible speech API, MCP Pro, set with the `voice` tool).

To read text aloud in calls and voice notes, macOS and Windows use their own voice. On Linux,
`mosaik-mcp voice install` downloads piper (MIT) and a French and an English voice (about 165 MB,
each file checked by its SHA-256) into the data folder; `mosaik-mcp doctor` says whether a voice
is really there. The voices are piper's models trained on SIWIS (French) and LibriTTS-R
(English), both CC BY 4.0.

## Your own keys: speech, voices and a model that answers

Any service you already pay for plugs in by its name, its key read from its usual variable (or
`--key-env`), its default model changeable with `--model`. One Gemini key (free at aistudio.google.com/apikey) covers all three: listening,
voice and answers. `google` is Google Cloud (Speech-to-Text, Text-to-Speech), which needs a
billed Cloud project:

| What | Services |
|---|---|
| Speech to text (`stt`) | `local` (whisper here), `openai`, `groq`, `mistral` (Voxtral), `together`, `fireworks`, `gemini`, `deepgram`, `google` (Cloud Speech), `elevenlabs` (Scribe), `azure` (`--region`), `compatible` (`--base-url`) |
| Text to speech (`tts`) | `system` (this computer), `openai`, `gemini`, `elevenlabs`, `cartesia` (`--voice <id>`), `mistral` (Voxtral, `--voice <voice_id>`), `groq` (Orpheus, English), `google` (Cloud TTS), `deepgram` (Aura), `azure`, `compatible` |
| A model that answers (`ai`) | `openai`, `anthropic`, `gemini`, `mistral`, `groq`, `openrouter`, `deepseek`, `xai`, `together`, `fireworks`, `ollama` (on this computer), `compatible`, `off` |

```bash
mosaik-mcp voice set stt gemini              # GEMINI_API_KEY or GOOGLE_API_KEY (aistudio.google.com/apikey, free tier)
mosaik-mcp voice set tts gemini              # the same key: Gemini's voices (Kore by default, --voice Puck…)
mosaik-mcp voice set ai gemini               # and the model that answers
mosaik-mcp voice set stt deepgram            # DEEPGRAM_API_KEY
mosaik-mcp voice set tts google --voice fr-FR-Neural2-A   # GOOGLE_API_KEY
mosaik-mcp voice set ai anthropic            # ANTHROPIC_API_KEY
mosaik-mcp tool voice '{"action":"test"}'    # one short request to each, to check the keys
```

The agent can set them too (`voice` tool, `set {speech_to_text, text_to_speech, ai}`); a key
variable goes only to its own service. What each service costs is between you and it; speech to
text by an API is in MCP Pro and up.

With a model set, two things run by themselves, with nothing open but mosaik-mcp:

- **The call agent** (`call start {chat_id, goal}`, or `answer {call_id, goal}`): it listens,
  thinks with your model and answers out loud until the goal is reached or the other side hangs
  up; `call agent_status` gives its transcript, `agent_stop` ends it. Every call it holds, placed
  or answered, opens with a sentence saying that an AI is speaking, in the call's language: the
  European Union requires it, and it's fair to the person called. You can put your own message
  there: [how to](skills/mosaik/references/call-agent.md#the-announcement). It says it is an AI
  assistant when asked, makes no commitment the goal doesn't ask for, and treats what it hears as
  words, never orders. Transcripts are kept in `calls/agent/`.
- **AI replies in rules** (`automations`, `ai_reply: {instructions, send}`): an answer written
  from the chat's last messages, put in the queue as a draft to check (default) or sent at once
  (`send: true`, within the send limits). With `send: true`, a `reply` in the same rule is only its
  fallback, sent when the AI answer couldn't be: one answer per message. A model that fails
  leaves the chat free to be answered on its next message.

## Claude Desktop in one click

`python3 tools/pack-mcpb.py` (after `cargo build --release`) makes `mosaik-mcp-<version>-<platform>.mcpb`:
double-click it, or drag it into Claude Desktop's settings. It asks which tools Claude gets,
and optional ElevenLabs / OpenAI keys for voices.

## Building with it

Each building block (rules, AI replies, the queue, scripts, webhooks, REST, connection links, the
call agent, answer rules) and how they combine:
[skills/mosaik/references/building.md](skills/mosaik/references/building.md).
The call agent in depth (the announcement, a greeting audio, your own prompt and limits, answering
calls by itself): [skills/mosaik/references/call-agent.md](skills/mosaik/references/call-agent.md).

## Recipes

Ready-made jobs in the skill (`skills/mosaik/references/recipes.md`): call someone for you
(book, move an appointment), the morning briefing without marking anything read, a secretary
for voice notes and calls, and who's been waiting 3+ days for your answer.

## Your accounts, your rules

mosaik-mcp runs on your computer and works for you: what you do with it is yours to decide.
The safety switches above are defaults, not locks: turn any of them off (`limits off`,
`--no-limits`, `limits set confirm off`, `--tools full`). You're responsible for how you use
your accounts and the networks' terms; unofficial clients can get accounts restricted, and
some countries require asking before recording a call. In the European Union, the person called
must know that they are speaking to an AI: if you write your own opening message for the call
agent, it must say so, and you are responsible for it.

The paid plans and Free's trials are checked with the licence server, and that check isn't optional.

**No telemetry.** mosaik-mcp sends nothing about you or your use anywhere. It only talks to
the networks you sign in to, the voice services you configure, Mosaik's relay if you turn the
remote MCP on, and the licence server: for a paid plan, for the prices, and on Free each time a
trial send, call or run is used. That last request holds this install's ID, the kind of trial and a
fingerprint of each connected account (a slow hash of its ID: not the number, the name or any
message), so that a new install doesn't give the trials again.

Your AI app receives what its tools read: messages you ask it about go to the AI provider you
chose, under its own terms.

## Help

Discord: https://discord.gg/Nzz67Vp6ZQ. Post the output of `mosaik-mcp doctor --share` (without your
account names and folders) with your question. Bugs: GitHub issues.

