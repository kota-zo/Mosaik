# @mosaik/sdk

Node 18+ client for mosaik-mcp's REST API. It has no dependencies.

The server runs on your own computer. Start it with `mosaik-mcp http`, which listens on
`127.0.0.1:8765` and prints its access token. You can also make one per app with
`mosaik-mcp token create my-app --write`. The full API is
described by `GET /v1/openapi.json`, or by `mosaik-mcp openapi`.

```js
import { Mosaik, verifyWebhook } from "@mosaik/sdk";

const mosaik = new Mosaik({ token: process.env.MOSAIK_TOKEN });

const { data } = await mosaik.accounts.list();
for await (const chat of mosaik.chats.all({ network: "whatsapp", unread_only: true })) {
  const { data } = await mosaik.messages.list(chat.chat_id, { limit: 20 });
  // …
}
await mosaik.messages.send(chatId, "On my way", { idempotencyKey: true });

// Events as they happen (long poll), from now on. Pass an AbortSignal to stop a pending poll:
const controller = new AbortController();
for await (const ev of mosaik.events.stream({ types: ["message.received", "account.status"], signal: controller.signal })) {
  console.log(ev.seq, ev.type, ev.data);
}
```

## Webhooks

Webhooks need MCP Agent.

```js
const { data: hook } = await mosaik.webhooks.create("https://example.com/mosaik", ["message.*"]);
// Keep hook.secret: it is shown only once.

// In your server, with the raw body:
if (!verifyWebhook(secret, req.headers["x-mosaik-signature"], rawBody)) return res.status(401).end();
```

## Errors

Each failure throws a `MosaikError` with `status`, `code` and `message`:

| code | status | what to do |
|---|---|---|
| `invalid_request` | 400 | fix the arguments |
| `plan_required` | 402 | `details` names the plan that does it |
| `forbidden` | 403 | the user said no, the token can't do it, or sending is stopped |
| `not_found` | 404 | no such chat, message or route |
| `in_progress` | 409 | the same Idempotency-Key is still running |
| `outcome_unknown` | 409 | check what happened before trying again; do not generate a new key automatically |
| `invalid_response` | 2xx | the server returned an invalid response or a cursor that did not advance |
| `idempotency_mismatch` | 422 | that key was used for another request |
| `rate_limited` | 429 | a send limit was reached: wait |
| `failed` | 422 | the network refused it: see `message` |

GET requests and requests with an idempotency key are eligible for retries on network errors,
including interrupted response bodies, on 429 and 5xx, and on 409 only when the code is
`in_progress`. A POST without a key is never sent twice. Aborted requests are not retried.
