# n8n workflows

Two workflows to import in n8n (Workflows → Import from file). Both talk to mosaik-mcp's REST
API (`mosaik-mcp http`, `POST /v1/tools/<tool>`), and to any OpenAI-compatible API for the AI step.

Plan: the REST API and webhook flows are MCP Agent (25 €/month or 240 €/year, 7 days free). On
Free, the discovery pack gives 10 runs over HTTP in all, enough to try one workflow; a send it
makes also takes one of the 15 trial sends. MCP Pro has the MCP over HTTP (/mcp), not the REST API.

## Setup

1. Run the HTTP server where n8n can reach it:
   `mosaik-mcp http 127.0.0.1:8765` (same machine). Another machine: keep it on 127.0.0.1 behind
   a reverse proxy that serves HTTPS, or `mosaik-mcp http 0.0.0.0:8765 --insecure-public` on a private
   network only (plain HTTP).
2. Make one token per use, no more than it needs:
   ```bash
   mosaik-mcp token create n8n-read                                   # read-only
   mosaik-mcp token create n8n-notes --write --tools send_message --chats '<your notes chat_id>'
   ```
3. In n8n, add **Header Auth** credentials (name `Authorization`, value `Bearer <token>`):
   - `Mosaik read-only token`: the n8n-read token;
   - `Mosaik token: send to my notes chat only`: the n8n-notes token (workflow 2);
   - `AI API key (Authorization: Bearer …)`: your OpenAI (or compatible) key.
4. Open the **Settings** node of each workflow: Mosaik's address, the AI's address and model.

## 1. Morning briefing (nothing marked as read) — `morning-briefing.json`

Every weekday at 8: the unread chats, their last messages, the voice notes transcribed, and a
briefing (waiting for an answer / good to know / noise). It only reads: nothing is marked as
read, no read receipt goes out. Send the briefing wherever you like (email, Telegram node…).

## 2. Incoming message → draft for approval — `incoming-draft.json`

A Mosaik automation calls the webhook for each new message:

```
automations {action: "set", name: "drafts", rule: {networks: ["whatsapp", "telegram"], webhook: "http://<n8n>/webhook/mosaik-incoming"}}
```

The workflow reads the conversation, asks the AI whether it needs an answer and drafts one, and
sends the draft to your own notes chat. You send the real answer yourself: nothing goes to the
other person.

Its calls carry `X-Mosaik-Trigger: incoming`: a flow started by someone else's message can't call,
broadcast or delete, whatever the message says (`X-Mosaik-Allow: call` to allow one).
