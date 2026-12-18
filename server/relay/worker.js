// mosaik-mcp's relay: gives a mosaik-mcp running on someone's computer a public https address
// (https://<relay>/u/<id>/mcp) that AI apps on the web and phone, and online agents, can
// add as a custom connector. The computer connects out to it (a WebSocket); the relay passes the
// HTTP requests and their answers along, and nothing else.
//
// What it does and doesn't do:
// - The authorization server (OAuth), the tokens and every decision are in mosaik-mcp, on the
//   computer. The relay can't make or check a token: it only passes bytes.
// - TLS ends here, at Cloudflare: while a request passes, its content is in this Worker's memory
//   in clear. It is never written anywhere: no storage of content, no logs (observability off in
//   wrangler.toml, no console calls). Per address it keeps one number: the time of the last
//   sign-in, so that a sign-in can't be replayed.
// - A computer signs in with its own Ed25519 key (its address is derived from it, 128 bits) and
//   its signed MCP Pro or MCP Agent licence (checked with the licence server's public key).
// - Limits: 8 MB per request, 64 MB per answer, 32 requests at once and 600 a minute per
//   address, 120 a minute per client IP; a computer that isn't connected gets a clear 503.
// - Answers can't run scripts on this origin (one origin shared by every user): every answer
//   carries a CSP without scripts or frames, and cookies stay in their own address's path.
//
// Routes:
//   GET  /connect                                  the computer's WebSocket (signed headers)
//   ANY  /u/<id>/<path>                            to that computer, as /<path>
//   GET  /.well-known/oauth-protected-resource/u/<id>/<path>   RFC 9728 discovery
//   GET  /.well-known/oauth-authorization-server/u/<id>        RFC 8414 discovery
//   GET  /.well-known/openid-configuration/u/<id>              (clients that look there)
//   GET  /                                         what this is

import { BODY_IDLE, MAX_REQUEST, MAX_ANSWER, CHUNK, MAX_STREAMS, PER_MINUTE, PER_IP_MINUTE, HEAD_TIMEOUT, IDLE_TIMEOUT, TO_COMPUTER, REQ_HEAD, REQ_BODY, REQ_END, RES_HEAD, RES_BODY, RES_END, RESET, checkSignIn, route, headersToComputer, headersToClient, frame, unframe } from "./relay.js"

function json(status, o, extra = {}) {
  return new Response(JSON.stringify(o), { status, headers: { "content-type": "application/json", "cache-control": "no-store", "x-content-type-options": "nosniff", ...extra } })
}

const ABOUT = `mosaik-mcp relay

This address passes requests between AI apps (on the web, on phones, online agents) and a mosaik-mcp
running on its user's own computer, which signs every request in and decides everything.
Requests pass through this relay's memory in clear (TLS ends at Cloudflare) and are never kept
or logged. Without a relay: mosaik-mcp remote tunnel <your own https address>.
https://github.com/kota-zo/Mosaik/tree/main/rust/mosaik-mcp
`

export default {
  async fetch(req, env) {
    const url = new URL(req.url)
    const origin = env.PUBLIC_ORIGIN || url.origin
    if (url.pathname === "/connect") {
      if (req.headers.get("upgrade") !== "websocket") return json(426, { error: "expected a websocket" })
      const r = await checkSignIn(req.headers, env.PREMIUM_PUBLIC_KEY)
      if (r.error) return json(r.status, { error: r.error })
      const h = new Headers({ upgrade: "websocket", "x-relay-kind": "connect", "x-relay-time": String(r.time), "x-relay-url": `${origin}/u/${r.id}` })
      return env.TUNNEL.get(env.TUNNEL.idFromName(r.id)).fetch(new Request(`${origin}/connect`, { headers: h }))
    }
    const to = route(url.pathname)
    if (!to) {
      if (url.pathname === "/" && req.method === "GET") return new Response(ABOUT, { headers: { "content-type": "text/plain; charset=utf-8" } })
      return json(404, { error: "not found" })
    }
    const len = Number(req.headers.get("content-length") || "0")
    if (len > MAX_REQUEST) return json(413, { error: "request too large (8 MB at most)" })
    const h = new Headers()
    for (const [k, v] of headersToComputer(req.headers)) h.set(k, v)
    h.set("x-relay-kind", "http")
    h.set("x-relay-id", to.id)
    h.set("x-relay-path", to.path)
    h.set("x-relay-query", url.search.slice(1))
    h.set("x-relay-method", req.method)
    h.set("x-relay-ip", req.headers.get("cf-connecting-ip") || "")
    const hasBody = !["GET", "HEAD"].includes(req.method)
    return env.TUNNEL.get(env.TUNNEL.idFromName(to.id)).fetch(new Request(`${origin}/http`, { method: "POST", headers: h, body: hasBody ? req.body : null, redirect: "manual" }))
  },
}

/** One address: its computer's WebSocket and the requests on their way to it. */
export class McpTunnel {
  constructor(ctx, env) {
    this.ctx = ctx
    this.env = env
    this.streams = new Map()
    this.next = 1
    this.minute = { start: 0, all: 0, ips: new Map() }
    this.ctx.setWebSocketAutoResponse(new WebSocketRequestResponsePair("ping", "pong"))
  }

  async fetch(req) {
    const kind = req.headers.get("x-relay-kind")
    if (kind === "connect") return this.connect(req)
    if (kind === "http") return this.http(req)
    return json(404, { error: "not found" })
  }

  async connect(req) {
    const time = Number(req.headers.get("x-relay-time"))
    const last = (await this.ctx.storage.get("last-sign-in")) || 0
    if (!(time > last)) return json(409, { error: "this sign-in was already used" })
    await this.ctx.storage.put("last-sign-in", time)
    for (const old of this.ctx.getWebSockets("computer")) {
      try { old.close(4000, "replaced by a new connection") } catch {}
    }
    this.failAll("the computer reconnected")
    const pair = new WebSocketPair()
    const [client, server] = [pair[0], pair[1]]
    this.ctx.acceptWebSocket(server, ["computer"])
    server.send(JSON.stringify({ t: "hello", url: req.headers.get("x-relay-url") }))
    return new Response(null, { status: 101, webSocket: client })
  }

  /** Counts a request; false when a limit is reached. */
  allow(ip) {
    const now = Date.now()
    if (now - this.minute.start > 60_000) this.minute = { start: now, all: 0, ips: new Map() }
    const n = (this.minute.ips.get(ip) || 0) + 1
    this.minute.ips.set(ip, n)
    this.minute.all++
    return this.minute.all <= PER_MINUTE && n <= PER_IP_MINUTE
  }

  async http(req) {
    const ws = this.ctx.getWebSockets("computer")[0]
    if (!ws) {
      return json(503, { error: "offline", error_description: "This mosaik-mcp isn't connected right now: its computer is off, asleep or offline, or its remote MCP is off. Try again later." }, { "retry-after": "30" })
    }
    if (!this.allow(req.headers.get("x-relay-ip") || "")) return json(429, { error: "too many requests" }, { "retry-after": "60" })
    if (this.streams.size >= MAX_STREAMS) return json(429, { error: "too many requests at once" }, { "retry-after": "5" })
    const id = this.next
    this.next = this.next >= 0x7fffffff ? 1 : this.next + 1
    const headers = []
    for (const k of TO_COMPUTER) {
      const v = req.headers.get(k)
      if (v !== null) headers.push([k, v])
    }
    const head = { method: req.headers.get("x-relay-method") || "GET", path: req.headers.get("x-relay-path") || "/", query: req.headers.get("x-relay-query") || "", headers }
    let resolveHead
    const headP = new Promise(r => (resolveHead = r))
    const s = { resolveHead, writer: null, size: 0, timer: null, done: false }
    this.streams.set(id, s)
    const send = (kind, data) => { try { ws.send(frame(kind, id, data)) } catch {} }
    send(REQ_HEAD, JSON.stringify(head))
    if (req.body) {
      // A body that stops coming, or fails (the client went away), frees its place at once.
      const reader = req.body.getReader()
      let total = 0
      let failed = null
      try {
        for (;;) {
          let timer
          const stalled = new Promise(r => (timer = setTimeout(() => r({ stalled: true }), BODY_IDLE)))
          const got = await Promise.race([reader.read(), stalled])
          clearTimeout(timer)
          if (got.stalled) { failed = [408, "the request's body stopped coming"]; break }
          if (got.done) break
          total += got.value.length
          if (total > MAX_REQUEST) { failed = [413, "request too large (8 MB at most)"]; break }
          for (let i = 0; i < got.value.length; i += CHUNK) send(REQ_BODY, got.value.subarray(i, i + CHUNK))
        }
      } catch {
        failed = [400, "the request's body failed"]
      }
      if (failed) {
        try { reader.cancel() } catch {}
        send(RESET, failed[1])
        this.streams.delete(id)
        return json(failed[0], { error: failed[1] })
      }
    }
    send(REQ_END)
    const timeout = new Promise(r => setTimeout(() => r({ timeout: true }), HEAD_TIMEOUT))
    const got = await Promise.race([headP, timeout])
    if (got.timeout || got.error) {
      this.streams.delete(id)
      send(RESET, "no answer")
      return json(got.timeout ? 504 : 502, { error: got.timeout ? "the computer didn't answer in time" : got.error })
    }
    const status = Number(got.status)
    const { readable, writable } = new TransformStream()
    s.writer = writable.getWriter()
    this.touch(id)
    if (s.done) this.end(id, "done", false)
    return new Response(readable, { status: status >= 200 && status <= 599 ? status : 502, headers: headersToClient(got.headers, req.headers.get("x-relay-id") || "") })
  }

  touch(id) {
    const s = this.streams.get(id)
    if (!s) return
    clearTimeout(s.timer)
    s.timer = setTimeout(() => this.end(id, "idle", true), IDLE_TIMEOUT)
  }

  end(id, why, reset) {
    const s = this.streams.get(id)
    if (!s) return
    clearTimeout(s.timer)
    this.streams.delete(id)
    if (reset) {
      for (const ws of this.ctx.getWebSockets("computer")) try { ws.send(frame(RESET, id, why)) } catch {}
    }
    if (s.writer) s.writer.close().catch(() => {})
    else s.resolveHead({ error: why })
  }

  failAll(why) {
    for (const [id, s] of this.streams) {
      clearTimeout(s.timer)
      if (s.writer) s.writer.abort(why).catch(() => {})
      else s.resolveHead({ error: why })
      this.streams.delete(id)
    }
  }

  webSocketMessage(ws, msg) {
    if (typeof msg === "string") return
    const f = unframe(msg)
    if (!f) return
    const s = this.streams.get(f.stream)
    if (!s) return
    if (f.kind === RES_HEAD) {
      let head
      try { head = JSON.parse(new TextDecoder().decode(f.data)) } catch { head = { status: 502, headers: [] } }
      s.resolveHead(head)
    } else if (f.kind === RES_BODY) {
      s.size += f.data.length
      if (s.size > MAX_ANSWER) return this.end(f.stream, "answer too large", true)
      this.touch(f.stream)
      if (s.writer) s.writer.write(f.data.slice()).catch(() => this.end(f.stream, "client gone", true))
    } else if (f.kind === RES_END) {
      s.done = true
      if (s.writer) this.end(f.stream, "done", false)
    } else if (f.kind === RESET) {
      this.end(f.stream, "reset by the computer", false)
    }
  }

  webSocketClose(ws, code) {
    this.failAll("the computer disconnected")
    try { ws.close(code === 1005 ? 1000 : code, "bye") } catch {}
  }

  webSocketError() {
    this.failAll("the computer disconnected")
  }
}
