# mosaik-mcp relay

A Cloudflare Worker that gives a computer running mosaik-mcp a public `https://` address for the
remote MCP (`mosaik-mcp remote on`): `https://<relay>/u/<32 hex>/mcp`. AI apps that run online add
it as a custom connector; the computer connects out to the relay with a WebSocket, and the relay
passes the HTTP requests and their answers along. Nothing else.

## What it does, and what it can't

- **Signs a computer in**: `GET /connect` (WebSocket) with an Ed25519 key made on the computer, the
  time, a signature over both and the SHA-256 of the licence token, and the licence token itself.
  The licence must be signed by the licence server (`PREMIUM_PUBLIC_KEY`, its public key), not
  expired, and MCP Pro or MCP Agent. The address is the hash of the key: only that computer can
  answer on it. A sign-in older than the last one for that address is refused (replays).
- **Passes requests**: `/u/<id>/…` and the OAuth discovery paths
  (`/.well-known/oauth-protected-resource/u/<id>/…`, `/.well-known/oauth-authorization-server/u/<id>`)
  go to that computer. Request headers are an allowlist; answer headers too (cookies only for the
  address's own path, redirects only inside the address or to https), and every answer gets a CSP
  without scripts or frames.
- **Can't grant anything**: OAuth (registration, consent, codes, tokens) runs on the computer, and
  access needs a code that the user approves there. The relay holds no token and no secret.
- **Keeps nothing**: no KV, no logs (Workers Logs off), no bodies stored. Per address, one stored
  number: the time of the last sign-in. Rate counters live in memory.
- **Limits**: 600 requests a minute per address, 120 per client IP, 32 at once, 8 MB a request,
  64 MB an answer, 60 s for the first byte of an answer, 15 min idle. 503 `offline` when the
  computer isn't connected.

**HTTPS ends at Cloudflare**, as for any Worker: while it passes a request on, the relay has it
in clear in its memory. That is said in the mosaik-mcp README, on the /mcp page and in the privacy
policy; `mosaik-mcp remote tunnel <https URL>` is the way without it.

Why a Worker of its own rather than a route of the licence server or LinkRelay: it carries other
people's requests in clear, so it gets nothing else (no Stripe, no KV, no signing key, no logs),
and a bug or an overload there can't touch licences.

## Tests

```bash
node server/relay/test/relay-unit.mjs     # the checks and formats (relay.js), no Cloudflare
node server/relay/test/remote-e2e.mjs     # wrangler dev + a test mosaik-mcp + a stand-in client
```

The end-to-end test builds mosaik-mcp (debug) with a throwaway licence key, signs a test licence
with it, runs `mosaik-mcp daemon` on an empty data folder, and goes through discovery,
registration, authorization with the code approved by `mosaik-mcp remote approve`, tokens,
tools/list and a call, refresh and its reuse detection, revocation, the stop switch, `remote off`
and an unknown address. It connects no account and sends nothing. Run `cargo build` again
afterwards to get the usual debug binary back.

## Deploying

1. In `wrangler.toml`, set `PREMIUM_PUBLIC_KEY` to the licence server's public key (base64, 32
   bytes: the same value the apps are built with). It is public: no secret goes in this Worker.
2. Optional: a custom domain (Workers → the Worker → Domains & Routes), then `PUBLIC_ORIGIN` set
   to it, so the addresses shown use it.
3. `npx wrangler@4 deploy -c server/relay/wrangler.toml`.
4. Check: `curl https://<relay>/` answers the plain-text notice; `curl -X POST
   https://<relay>/u/00000000000000000000000000000000/mcp` answers 503 `offline`.
5. Build mosaik-mcp releases with `MOSAIK_RELAY=https://<relay>` (its default relay;
   `MOSAIK_MCP_RELAY` or `remote on --relay` override it at run time).
