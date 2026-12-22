# Building with Mosaik: the pieces and how they fit

Mosaik gives an agent (or your own code) the same building blocks on every network. Nearly
anything can be built by combining them. This page lists each block, where it runs, and what can
be made from it.

## The building blocks

| Block | What it does | Where | Plan |
|---|---|---|---|
| Everyday tools | read, search, send, react, files, voice notes, start chats | MCP | Free reads, Pro sends |
| `mosaik_call` + `explore` | every engine feature (groups, polls, stories, scheduling, ghost mode, edits…) | MCP, REST | Pro |
| `run_script` | a Rhai script that does many things in one call, with the result only | MCP, REST, rules | Agent |
| `automations` rules | run by themselves on each incoming message or at a time | background | Agent |
| `ai_reply` in a rule | an answer drafted or sent by your own model | background | Agent |
| `automations queue` | messages queued for an agent, with `confirm` + `ack` so nothing is lost | MCP, REST | Agent |
| `events` + webhooks | every message, status, reaction, call and account change, signed, retried, in order | HTTP POST to your server | Agent |
| `wait_for_messages` | long poll for what comes, with `gap` when something may be missing | MCP | Free |
| REST API + OpenAPI | the same tools over HTTP, with scoped tokens and `Idempotency-Key` | HTTP | Agent |
| Connection links | a page where *someone else* connects their account to your install | HTTP | Pro |
| `call` | place, answer, speak, listen; the call agent holds a call by itself | MCP, REST | Agent |
| Answer rules | answer incoming calls by themselves: the AI announcement, a greeting audio, then the agent | background | Agent |
| `voice` | choose speech-to-text, the voices and the model (your own keys, or local) | MCP, CLI | Free (local) |

Limits stay on whatever you build: human pace, a stop switch (`mosaik-mcp panic`), an audit
log, and what an agent handling an incoming message may do (`allow_tools`).

## How they connect

```
 incoming message ──► rule ──► reply / react / ai_reply / script / webhook / queue
                                                                │
 your agent ◄── automations queue {confirm} ◄────────────────────┘
 your server ◄── events webhooks (message.*, call.*, account.status)
 your server ──► REST API (send, call, run_script…) with Idempotency-Key
 incoming call ──► answer rule ──► AI announcement ──► greeting audio ──► call agent ──► call.ended webhook
```

## Ideas, from simple to ambitious

- **Away message per network**: a rule with `away` hours and a `reply`.
- **Instagram lead capture**: a rule on Instagram DMs with `words: ["price", "tarif"]`, an
  `ai_reply` drafted with your price list in `instructions`, `queue: true` for a human to check,
  and a `webhook` to your CRM.
- **Shared-content inbox**: `shared: "reel"` puts every reel your friends send into the queue; an
  agent summarises them once a day.
- **Morning digest**: a timed rule (`at: {time: "08:00"}`) with a `script` that reads the unread
  chats and sends you a summary on Telegram.
- **Answering service**: answer rules for after-hours calls, a recorded greeting in your voice,
  an agent that takes messages; `call.ended` posts the transcript to Slack. See
  `call-agent.md`.
- **Appointment booking by phone**: `call start {chat_id, goal: "book…", instructions: "…"}`;
  `agent_status` follows it live.
- **One inbox for a team**: an n8n flow fed by webhooks, answers sent back through the REST API
  with an `Idempotency-Key`, so a retry never sends twice.
- **Client onboarding**: a connection link per client, so each one connects their own WhatsApp
  to your install, and only the networks you allow.
- **Anything else**: `explore` lists every method of the engine; `run_script` chains them; rules
  run them on events. When a block is missing, a script usually fills the gap.

## Control for the user

- Every rule can be switched off (`on: false`), limited to chats, networks, groups, words, shared
  types and hours, and rate-limited (`every_hours`).
- An agent's own allowances are listed by the user (`allow_tools`). A call, a broadcast or a
  deletion is never made because a message came in.
- The call agent's whole prompt, opening message, greeting, limits and voice are the user's
  (`call configure`).
- HTTP tokens can be read-only, limited to some tools, networks or chats, and revoked.
- `mosaik-mcp panic` stops everything that sends, at once; `resume` starts it again.
- Everything sent is in the audit log, and each automation's last runs are listed by
  `automations list`.

See also: `scripting.md` (Rhai), `workflows.md` (engine methods), `recipes.md` (ready-made
prompts), `call-agent.md` (calls), and the README (REST, webhooks, tokens).
