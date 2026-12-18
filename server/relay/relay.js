// mosaik-mcp's relay: the checks and formats, apart from the Worker (worker.js) so that they can
// be tested without Cloudflare (test/relay-unit.mjs). The Workers runtime only takes handlers and
// classes as a Worker's exports.

export const MAX_REQUEST = 8 << 20
export const MAX_ANSWER = 64 << 20
export const CHUNK = 64 << 10
export const MAX_STREAMS = 32
export const PER_MINUTE = 600
export const PER_IP_MINUTE = 120
export const HEAD_TIMEOUT = 60_000
/** The longest pause while a request's body comes in. */
export const BODY_IDLE = 20_000
export const IDLE_TIMEOUT = 15 * 60_000
export const SIGN_IN_WINDOW = 120_000

export const REQ_HEAD = 1, REQ_BODY = 2, REQ_END = 3, RES_HEAD = 4, RES_BODY = 5, RES_END = 6, RESET = 7

export const TO_COMPUTER = ["accept", "accept-language", "content-type", "authorization", "cookie", "mcp-session-id", "mcp-protocol-version", "last-event-id", "user-agent", "origin"]
const TO_CLIENT = ["content-type", "cache-control", "www-authenticate", "location", "set-cookie", "mcp-session-id", "refresh", "content-security-policy", "x-frame-options", "referrer-policy", "x-content-type-options", "cross-origin-opener-policy", "retry-after"]
// Added to every answer from a computer (one more CSP: browsers apply both).
const RELAY_CSP = "script-src 'none'; object-src 'none'; frame-ancestors 'none'; base-uri 'none'"

const enc = new TextEncoder()

export function b64urlDecode(s) {
  s = String(s).replace(/-/g, "+").replace(/_/g, "/")
  while (s.length % 4) s += "="
  const bin = atob(s)
  return Uint8Array.from(bin, c => c.charCodeAt(0))
}

function b64Decode(s) {
  return Uint8Array.from(atob(String(s)), c => c.charCodeAt(0))
}

const hex = b => [...new Uint8Array(b)].map(x => x.toString(16).padStart(2, "0")).join("")

/** The address id of a device key: 128 bits of SHA-256("mosaik-mcp-relay-id\n" + key). */
export async function relayId(publicKey) {
  const prefix = enc.encode("mosaik-mcp-relay-id\n")
  const buf = new Uint8Array(prefix.length + publicKey.length)
  buf.set(prefix)
  buf.set(publicKey, prefix.length)
  return hex(await crypto.subtle.digest("SHA-256", buf)).slice(0, 32)
}

/** A licence token signed by the licence server, for an MCP plan, not expired. Its claims, or null. */
export async function checkLicence(token, publicKeyB64, nowMs = Date.now()) {
  try {
    const [body, sig] = String(token || "").split(".")
    if (!body || !sig || !publicKeyB64) return null
    const key = await crypto.subtle.importKey("raw", b64Decode(publicKeyB64), { name: "Ed25519" }, false, ["verify"])
    if (!await crypto.subtle.verify({ name: "Ed25519" }, key, b64urlDecode(sig), enc.encode(body))) return null
    const c = JSON.parse(new TextDecoder().decode(b64urlDecode(body)))
    if (c.v !== 1 || !(c.e * 1000 > nowMs)) return null
    const mcp = c.m === "pro" || c.m === "agent" || /^mcp_/.test(c.p || "")
    return mcp ? c : null
  } catch {
    return null
  }
}

/** The computer's sign-in: its key, the time, its signature over both and the licence's hash. Its address id, or an error. */
export async function checkSignIn(headers, publicKeyB64, nowMs = Date.now()) {
  const keyB64 = headers.get("x-mosaik-key") || ""
  const time = Number(headers.get("x-mosaik-time") || "")
  const sig = headers.get("x-mosaik-sig") || ""
  const licence = headers.get("x-mosaik-licence") || ""
  let key
  try { key = b64urlDecode(keyB64) } catch { return { error: "bad key", status: 400 } }
  if (key.length !== 32) return { error: "bad key", status: 400 }
  if (!Number.isFinite(time) || Math.abs(nowMs - time) > SIGN_IN_WINDOW) return { error: "the computer's clock is off by more than 2 minutes", status: 401 }
  const claims = await checkLicence(licence, publicKeyB64, nowMs)
  if (!claims) return { error: "the remote MCP needs a valid MCP Pro or MCP Agent licence", status: 402 }
  const lh = hex(await crypto.subtle.digest("SHA-256", enc.encode(licence)))
  const message = `mosaik-mcp-relay/1\n${time}\n${keyB64}\n${lh}`
  let ok = false
  try {
    const k = await crypto.subtle.importKey("raw", key, { name: "Ed25519" }, false, ["verify"])
    ok = await crypto.subtle.verify({ name: "Ed25519" }, k, b64urlDecode(sig), enc.encode(message))
  } catch {}
  if (!ok) return { error: "bad signature", status: 401 }
  return { id: await relayId(key), time }
}

/** Which computer a public path is for, and its path there. Null: not a relayed path. */
export function route(pathname) {
  let m = pathname.match(/^\/u\/([0-9a-f]{32})(\/.*)?$/)
  if (m) return { id: m[1], path: m[2] || "/" }
  m = pathname.match(/^\/\.well-known\/(oauth-protected-resource|oauth-authorization-server|openid-configuration)\/u\/([0-9a-f]{32})(\/.*)?$/)
  if (m) return { id: m[2], path: `/.well-known/${m[1]}${m[3] || ""}` }
  return null
}

/** The request headers a computer gets. */
export function headersToComputer(h) {
  const out = []
  for (const k of TO_COMPUTER) {
    const v = h.get(k)
    if (v !== null) out.push([k, v])
  }
  return out
}

/** The answer headers a client gets: known ones only; cookies only for this address's own path. */
export function headersToClient(list, id) {
  const h = new Headers()
  for (const [k0, v] of Array.isArray(list) ? list : []) {
    const k = String(k0).toLowerCase()
    if (!TO_CLIENT.includes(k) || typeof v !== "string" || /[\r\n]/.test(v)) continue
    if (k === "set-cookie") {
      const path = /;\s*path=([^;]*)/i.exec(v)?.[1]?.trim() || ""
      if (/;\s*domain=/i.test(v) || !path.startsWith(`/u/${id}/`) || path.split("/").some(p => p === ".." || p === ".")) continue
    }
    if (k === "location" && !(v.startsWith("/u/" + id + "/") || /^https:\/\//i.test(v) || /^http:\/\/(localhost|127\.0\.0\.1|\[::1\])[:/]/i.test(v))) continue
    h.append(k, v)
  }
  h.append("content-security-policy", RELAY_CSP)
  h.set("x-content-type-options", "nosniff")
  h.set("strict-transport-security", "max-age=31536000")
  h.set("referrer-policy", "no-referrer")
  return h
}

export function frame(kind, stream, payload) {
  const p = payload instanceof Uint8Array ? payload : enc.encode(payload || "")
  const out = new Uint8Array(5 + p.length)
  out[0] = kind
  new DataView(out.buffer).setUint32(1, stream)
  out.set(p, 5)
  return out
}

export function unframe(buf) {
  const b = new Uint8Array(buf)
  if (b.length < 5) return null
  return { kind: b[0], stream: new DataView(b.buffer, b.byteOffset).getUint32(1), data: b.subarray(5) }
}

