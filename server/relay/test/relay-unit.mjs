// The relay's checks, without Cloudflare: sign-in, licence, routes, headers, frames.
//   node server/relay/test/relay-unit.mjs
import assert from "node:assert/strict"
import { generateKeyPairSync, sign, createHash } from "node:crypto"
import { checkSignIn, checkLicence, route, headersToClient, headersToComputer, frame, unframe, relayId, RES_BODY } from "../relay.js"

const b64u = b => Buffer.from(b).toString("base64url")
const raw = pub => pub.export({ format: "der", type: "spki" }).subarray(-32)
let n = 0
const test = async (name, f) => { await f(); n++; console.log("ok", name) }

const server = generateKeyPairSync("ed25519")
const serverPub = raw(server.publicKey).toString("base64")
const licence = (claims) => {
  const body = b64u(JSON.stringify(claims))
  return `${body}.${b64u(sign(null, Buffer.from(body), server.privateKey))}`
}
const now = Date.now()
const good = licence({ v: 1, k: "abcdefgh", p: "mcp_pro_monthly", d: "x", e: Math.floor(now / 1000) + 3600, i: 0, a: "premium", m: "pro" })
const device = generateKeyPairSync("ed25519")
const devKey = b64u(raw(device.publicKey))
const signIn = (time, lic, key = device.privateKey, keyB64 = devKey) => {
  const lh = createHash("sha256").update(lic).digest("hex")
  const sig = b64u(sign(null, Buffer.from(`mosaik-mcp-relay/1\n${time}\n${keyB64}\n${lh}`), key))
  return new Headers({ "x-mosaik-key": keyB64, "x-mosaik-time": String(time), "x-mosaik-sig": sig, "x-mosaik-licence": lic })
}

await test("a licence for an MCP plan, signed and current", async () => {
  assert.ok(await checkLicence(good, serverPub, now))
  assert.equal(await checkLicence(licence({ v: 1, p: "premium_monthly", e: Math.floor(now / 1000) + 3600 }), serverPub, now), null, "the app's plan only")
  assert.equal(await checkLicence(licence({ v: 1, m: "pro", p: "mcp_pro_monthly", e: Math.floor(now / 1000) - 1 }), serverPub, now), null, "expired")
  const other = generateKeyPairSync("ed25519")
  const body = b64u(JSON.stringify({ v: 1, m: "agent", e: Math.floor(now / 1000) + 99 }))
  assert.equal(await checkLicence(`${body}.${b64u(sign(null, Buffer.from(body), other.privateKey))}`, serverPub, now), null, "signed by someone else")
  assert.equal(await checkLicence("garbage", serverPub, now), null)
  assert.equal(await checkLicence(good, "", now), null, "no key configured: nobody")
})

await test("the computer signs in with its own key", async () => {
  const r = await checkSignIn(signIn(now, good), serverPub, now)
  assert.equal(r.id, await relayId(raw(device.publicKey)))
  assert.match(r.id, /^[0-9a-f]{32}$/)
  assert.equal((await checkSignIn(signIn(now - 200_000, good), serverPub, now)).status, 401, "old time")
  assert.equal((await checkSignIn(signIn(now, "x.y"), serverPub, now)).status, 402, "no licence")
  // Someone else's key can't sign for this address.
  const thief = generateKeyPairSync("ed25519")
  assert.equal((await checkSignIn(signIn(now, good, thief.privateKey, devKey), serverPub, now)).error, "bad signature")
  // The signature covers the licence: swapping it breaks it.
  const h = signIn(now, good)
  h.set("x-mosaik-licence", licence({ v: 1, k: "zzzzzzzz", p: "mcp_agent_monthly", d: "y", e: Math.floor(now / 1000) + 3600, m: "agent" }))
  assert.equal((await checkSignIn(h, serverPub, now)).error, "bad signature")
})

await test("the address id matches mosaik-mcp's (remote.rs relay_id)", async () => {
  // SigningKey::from_bytes([7; 32]) in Rust: its public key, and the id Rust computes.
  const pk = Buffer.from("ea4a6c63e29c520abef5507b132ec5f9954776aebebe7b92421eea691446d22c", "hex")
  assert.equal(await relayId(pk), "3f7b9222f783e3786bfd4fd4d4f913bc")
})

await test("routes", () => {
  const id = "0123456789abcdef0123456789abcdef"
  assert.deepEqual(route(`/u/${id}/mcp`), { id, path: "/mcp" })
  assert.deepEqual(route(`/u/${id}`), { id, path: "/" })
  assert.deepEqual(route(`/.well-known/oauth-protected-resource/u/${id}/mcp`), { id, path: "/.well-known/oauth-protected-resource/mcp" })
  assert.deepEqual(route(`/.well-known/oauth-authorization-server/u/${id}`), { id, path: "/.well-known/oauth-authorization-server" })
  assert.deepEqual(route(`/.well-known/openid-configuration/u/${id}`), { id, path: "/.well-known/openid-configuration" })
  assert.equal(route(`/u/${id.toUpperCase()}/mcp`), null)
  assert.equal(route(`/u/123/mcp`), null)
  assert.equal(route(`/connect`), null)
})

await test("headers: only known ones, cookies kept in their address", () => {
  const id = "0123456789abcdef0123456789abcdef"
  const out = headersToClient([
    ["Content-Type", "text/html"], ["set-cookie", `mosaik_auth=1; Path=/u/${id}/authorize; HttpOnly`],
    ["set-cookie", "evil=1; Path=/"], ["set-cookie", `x=1; Path=/u/${id}/; Domain=example.org`],
    ["set-cookie", `y=1; Path=/u/ffffffffffffffffffffffffffffffff/`], ["x-powered-by", "x"], ["location", "javascript:alert(1)"],
    ["location", "https://chatgpt.com/cb?code=1"], ["refresh", "3"], ["content-type", "a\r\nb"],
  ], id)
  assert.deepEqual(out.getSetCookie(), [`mosaik_auth=1; Path=/u/${id}/authorize; HttpOnly`])
  assert.equal(out.get("x-powered-by"), null)
  assert.equal(out.get("location"), "https://chatgpt.com/cb?code=1")
  assert.match(out.get("content-security-policy"), /script-src 'none'/)
  assert.match(out.get("content-security-policy"), /frame-ancestors 'none'/)
  const to = headersToComputer(new Headers({ authorization: "Bearer x", "cf-connecting-ip": "1.2.3.4", "x-relay-kind": "connect", "mcp-session-id": "s" }))
  assert.deepEqual(to, [["authorization", "Bearer x"], ["mcp-session-id", "s"]])
})

await test("frames as mosaik-mcp reads them", () => {
  const f = frame(RES_BODY, 0x01020304, new Uint8Array([97, 98, 99]))
  assert.deepEqual([...f.subarray(0, 5)], [5, 1, 2, 3, 4])
  const u = unframe(f.buffer)
  assert.equal(u.kind, RES_BODY)
  assert.equal(u.stream, 0x01020304)
  assert.equal(new TextDecoder().decode(u.data), "abc")
  assert.equal(unframe(new Uint8Array([1, 2]).buffer), null)
})

console.log(`${n}/6 relay checks passed`)
