// The paired devices' relay: a phone and its computer, when they are not on the same network,
// meet in a room (`/link/<32 hex digits>`) and this Durable Object passes their bytes from one
// to the other. Everything it carries is end-to-end encrypted (Noise, in the app's engine): it
// sees an opaque room name and ciphertext, keeps nothing, and writes nothing to KV.
//
// Sockets are tagged with their side (`?r=pc` or `?r=phone`): a device coming back replaces its
// own stale socket, never the other device's. Text frames go from the relay to the devices only:
// "peer" when both are in the room, "gone" when the other one left. Pings are answered without
// waking the object (WebSocket hibernation), so an idle room costs nothing.

const MAX_FRAME = 65600 // a Noise message (65,535 bytes) and its one-byte prefix
const SIDES = ["pc", "phone"]

export class LinkRelay {
  constructor(ctx, env) {
    this.ctx = ctx
    this.ctx.setWebSocketAutoResponse(new WebSocketRequestResponsePair("ping", "pong"))
  }

  async fetch(req) {
    if (req.headers.get("Upgrade") !== "websocket") return new Response("expected a websocket", { status: 426 })
    const side = new URL(req.url).searchParams.get("r")
    if (!SIDES.includes(side)) return new Response("unknown side", { status: 400 })
    for (const old of this.ctx.getWebSockets(side)) old.close(4000, "replaced")
    const pair = new WebSocketPair()
    const [client, server] = [pair[0], pair[1]]
    this.ctx.acceptWebSocket(server, [side])
    const other = this.ctx.getWebSockets(side === "pc" ? "phone" : "pc")
    if (other.length) {
      for (const o of other) safeSend(o, "peer")
      server.send("peer")
    }
    return new Response(null, { status: 101, webSocket: client })
  }

  webSocketMessage(ws, msg) {
    if (typeof msg === "string") return
    if (msg.byteLength > MAX_FRAME) return ws.close(1009, "frame too long")
    const side = this.ctx.getTags(ws)[0]
    for (const o of this.ctx.getWebSockets(side === "pc" ? "phone" : "pc")) safeSend(o, msg)
  }

  webSocketClose(ws, code) {
    this.left(ws)
    try { ws.close(code === 1005 ? 1000 : code, "bye") } catch {}
  }

  webSocketError(ws) {
    this.left(ws)
  }

  left(ws) {
    const side = this.ctx.getTags(ws)[0]
    for (const o of this.ctx.getWebSockets(side === "pc" ? "phone" : "pc")) safeSend(o, "gone")
  }
}

function safeSend(ws, data) {
  try { ws.send(data) } catch {}
}

/** `/link/<room>`: to the room's Durable Object (one per room name). */
export function linkRoute(req, env, url) {
  const room = url.pathname.slice("/link/".length)
  if (!/^[0-9a-f]{32}$/.test(room)) return new Response("not found", { status: 404 })
  return env.LINK_RELAY.get(env.LINK_RELAY.idFromName(room)).fetch(req)
}
