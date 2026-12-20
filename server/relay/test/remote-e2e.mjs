// The remote MCP from end to end, nothing real: the relay under `wrangler dev`, mosaik-mcp built
// with a throwaway licence key, running as `daemon` on an empty data folder with a test MCP Pro
// licence, and a stand-in MCP client that does what AI apps with custom connectors do: discovery, dynamic
// registration, authorization with PKCE (the code approved here with `mosaik-mcp remote
// approve`), tokens, tools/list and a tool call, refresh, then reuse detection, revocation, the
// stop switch, `remote off` and an address nobody holds. No account is connected: nothing can be
// sent anywhere.
//
//   node server/relay/test/remote-e2e.mjs
//
// Builds mosaik-mcp (debug) with PREMIUM_PUBLIC_KEY set to the test key below: the next normal
// `cargo build` builds it again without it.
import { spawn, execFileSync } from "node:child_process"
import { mkdtempSync, mkdirSync, writeFileSync, readFileSync, rmSync, existsSync } from "node:fs"
import { tmpdir } from "node:os"
import { join, dirname, resolve } from "node:path"
import { fileURLToPath } from "node:url"
import { createHash, randomBytes, sign, createPrivateKey } from "node:crypto"
import assert from "node:assert/strict"

const here = dirname(fileURLToPath(import.meta.url))
const root = resolve(here, "..", "..", "..")
const crate = join(root, "rust", "mosaik-mcp")
const PORT = 9500 + Math.floor(Math.random() * 300)
const origin = `http://127.0.0.1:${PORT}`

// A fixed throwaway Ed25519 key, for this test only (fixed so that the build is reused between
// runs): it signs nothing outside it.
const SEED = Buffer.alloc(32, 42)
const testKey = createPrivateKey({ key: Buffer.concat([Buffer.from("302e020100300506032b657004220420", "hex"), SEED]), format: "der", type: "pkcs8" })
const pub = (await import("node:crypto")).createPublicKey(testKey).export({ format: "der", type: "spki" }).subarray(-32).toString("base64")
const b64u = b => Buffer.from(b).toString("base64url")

const dir = mkdtempSync(join(tmpdir(), "mosaik-remote-e2e-"))
const conf = join(dir, "wrangler.toml")
writeFileSync(conf, `name = "mosaik-mcp-relay-e2e"
main = "${join(root, "server", "relay", "worker.js")}"
compatibility_date = "2026-11-01"
[observability]
enabled = false
[[durable_objects.bindings]]
name = "TUNNEL"
class_name = "McpTunnel"
[[migrations]]
tag = "v1"
new_sqlite_classes = ["McpTunnel"]
[vars]
PREMIUM_PUBLIC_KEY = "${pub}"
`)

let wlog = ""
const worker = spawn("npx", ["--yes", "wrangler@4", "dev", "-c", conf, "--ip", "127.0.0.1", "--port", String(PORT), "--persist-to", join(dir, "state"), "--show-interactive-dev-session=false", "--log-level", "log"], { stdio: ["ignore", "pipe", "pipe"], detached: true })
worker.stdout.on("data", d => (wlog += d))
worker.stderr.on("data", d => (wlog += d))
let daemon = null
const stop = () => {
  try { process.kill(-worker.pid, "SIGTERM") } catch {}
  try { if (daemon) process.kill(daemon.pid, "SIGTERM") } catch {}
  rmSync(dir, { recursive: true, force: true })
}
process.on("exit", stop)

console.log("building mosaik-mcp with the test licence key…")
const target = process.env.CARGO_TARGET_DIR || join(crate, "target")
execFileSync("cargo", ["build", "--quiet"], { cwd: crate, stdio: "inherit", env: { ...process.env, CARGO_INCREMENTAL: "0", PREMIUM_PUBLIC_KEY: pub } })
const bin = join(target, "debug", "mosaik-mcp")
for (let i = 0; ; i++) {
  try { if ((await fetch(`${origin}/`)).ok) break } catch {}
  if (i > 120) { console.error(wlog); throw new Error("wrangler dev did not start") }
  await new Promise(r => setTimeout(r, 500))
}

// ---- An empty data folder with a test MCP Pro licence, the remote MCP on ----
const data = join(dir, "mcp")
mkdirSync(data, { mode: 0o700 })
const install = randomBytes(16).toString("hex")
writeFileSync(join(data, "install-id"), install)
const device = createHash("sha256").update(`omnichat-device:${install}`).digest("base64url").slice(0, 22)
const now = Math.floor(Date.now() / 1000)
const licence = expires => {
  const body = b64u(JSON.stringify({ v: 1, k: "MOSKE2E0", p: "mcp_pro_monthly", d: device, e: expires, i: now - 60, a: "premium", m: "pro" }))
  writeFileSync(join(data, "premium.json"), JSON.stringify({ token: `${body}.${b64u(sign(null, Buffer.from(body), testKey))}`, key: "MOSK-E2E0-TEST-ONLY" }))
}
licence(now + 3600)
writeFileSync(join(data, "remote.json"), JSON.stringify({ enabled: true, mode: "relay", relay: origin }))
// No keyring: with it, the install ID is tied to this computer's and the test licence isn't for it.
const env = { ...process.env, MOSAIK_MCP_LANG: "en", MOSAIK_MCP_NO_KEYRING: "1", RUST_LOG: "warn" }
delete env.DISPLAY
delete env.WAYLAND_DISPLAY
const run = (...args) => new Promise(res => {
  const c = spawn(bin, ["--data-dir", data, ...args], { env, stdio: ["ignore", "pipe", "pipe"] })
  let out = "", err = ""
  c.stdout.on("data", d => (out += d))
  c.stderr.on("data", d => (err += d))
  c.on("close", code => res({ code, out, err }))
})
const state = () => existsSync(join(data, "remote-state.json")) ? JSON.parse(readFileSync(join(data, "remote-state.json"), "utf8")) : {}
const until = async (what, f, ms = 30_000) => {
  for (let t = 0; t < ms; t += 250) {
    const v = await f()
    if (v) return v
    await new Promise(r => setTimeout(r, 250))
  }
  throw new Error(`timed out waiting for ${what}`)
}
daemon = spawn(bin, ["--data-dir", data, "daemon"], { env, stdio: ["ignore", "ignore", "pipe"] })
let dlog = ""
daemon.stderr.on("data", d => (dlog += d))

let passed = 0
async function check(name, fn) {
  try { await fn(); passed++; console.log(`ok   ${name}`) } catch (e) { console.log(`FAIL ${name}\n     ${e.stack}`); process.exitCode = 1 }
}

// ---- The stand-in client ----
const verifier = b64u(randomBytes(48))
const challenge = createHash("sha256").update(verifier).digest("base64url")
const REDIRECT = "https://client.example/oauth/callback"
let mcpUrl, issuer, meta, clientId, tokens, cookie, code6, waitUrl
const form = o => new URLSearchParams(o).toString()
const post = (url, o, headers = {}) => fetch(url, { method: "POST", headers: { "content-type": "application/x-www-form-urlencoded", ...headers }, body: form(o), redirect: "manual" })
let rpcId = 0
const rpc = async (token, method, params, session) => {
  const r = await fetch(mcpUrl, {
    method: "POST",
    headers: { authorization: `Bearer ${token}`, accept: "application/json, text/event-stream", "content-type": "application/json", "mcp-protocol-version": "2025-06-18", ...(session ? { "mcp-session-id": session } : {}) },
    body: JSON.stringify({ jsonrpc: "2.0", id: ++rpcId, method, params }),
  })
  const text = await r.text()
  const line = text.split("\n").filter(l => l.startsWith("data:")).map(l => l.slice(5).trim()).filter(Boolean).pop()
  let json = null
  try { json = JSON.parse(line || text) } catch {}
  return { status: r.status, session: r.headers.get("mcp-session-id"), json, text, headers: r.headers }
}
const initialized = async token => {
  const i = await rpc(token, "initialize", { protocolVersion: "2025-06-18", capabilities: {}, clientInfo: { name: "e2e", version: "1" } })
  assert.equal(i.status, 200, i.text)
  await fetch(mcpUrl, { method: "POST", headers: { authorization: `Bearer ${token}`, accept: "application/json, text/event-stream", "content-type": "application/json", "mcp-protocol-version": "2025-06-18", "mcp-session-id": i.session }, body: JSON.stringify({ jsonrpc: "2.0", method: "notifications/initialized" }) })
  return i.session
}

/** The browser and the user: authorize, choose, the code approved on the computer. The code for the client. */
const authorizeAll = async (profile = "read") => {
  const q = new URLSearchParams({ response_type: "code", client_id: clientId, redirect_uri: REDIRECT, code_challenge: challenge, code_challenge_method: "S256", state: "st-123", resource: mcpUrl, scope: "mosaik" })
  const page = await fetch(`${meta.authorization_endpoint}?${q}`)
  assert.equal(page.status, 200)
  const html = await page.text()
  cookie = page.headers.get("set-cookie").split(";")[0]
  const req = /name="req" value="([0-9a-f]+)"/.exec(html)[1]
  const csrf = /name="csrf" value="([0-9a-f]+)"/.exec(html)[1]
  const action = /action="([^"]+)"/.exec(html)[1]
  const c = await post(`${new URL(meta.issuer).origin}${action}`, { req, csrf, profile, go: "yes" }, { cookie })
  assert.equal(c.status, 303, `${c.status} ${await c.clone().text()} cookie=${cookie} action=${action}`)
  waitUrl = `${new URL(meta.issuer).origin}${c.headers.get("location")}`
  const w = await (await fetch(waitUrl, { headers: { cookie } })).text()
  code6 = /remote approve (\d{3} \d{3})/.exec(w)[1].replace(" ", "")
  const a = await run("remote", "approve", code6, "--yes")
  assert.equal(a.code, 0, a.out + a.err)
  const done = await fetch(waitUrl, { headers: { cookie } })
  const to = /url=(.*)$/.exec(done.headers.get("refresh"))[1]
  assert.ok(to.startsWith(`${REDIRECT}?code=`), to)
  const u = new URL(to)
  assert.equal(u.searchParams.get("state"), "st-123")
  assert.equal(u.searchParams.get("iss"), meta.issuer)
  return u.searchParams.get("code")
}

await check("the daemon connects to the relay and gets its address", async () => {
  const st = await until("the relay connection", () => state().connected && state())
  assert.match(st.url, new RegExp(`^${origin}/u/[0-9a-f]{32}/mcp$`))
  mcpUrl = st.url
  const s = await run("remote", "status")
  assert.match(s.out, /Remote MCP: on, through Mosaik's relay\./)
  assert.ok(s.out.includes(mcpUrl))
})

await check("discovery: 401 → protected resource metadata → authorization server metadata", async () => {
  const r = await rpc("nope", "initialize", {})
  assert.equal(r.status, 401)
  const www = r.headers.get("www-authenticate")
  const prm = /resource_metadata="([^"]+)"/.exec(www)[1]
  assert.equal(prm, mcpUrl.replace(/\/u\/([0-9a-f]+)\/mcp$/, "/.well-known/oauth-protected-resource/u/$1/mcp"))
  const res = await (await fetch(prm)).json()
  assert.equal(res.resource, mcpUrl)
  issuer = res.authorization_servers[0]
  const id = /\/u\/([0-9a-f]+)$/.exec(issuer)[1]
  meta = await (await fetch(`${origin}/.well-known/oauth-authorization-server/u/${id}`)).json()
  assert.equal(meta.issuer, issuer)
  assert.deepEqual(meta.code_challenge_methods_supported, ["S256"])
  assert.equal(meta.registration_endpoint, `${issuer}/register`)
})

await check("dynamic registration: https or loopback redirect URIs only", async () => {
  const bad = await fetch(meta.registration_endpoint, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ redirect_uris: ["http://evil.example/cb"] }) })
  assert.equal(bad.status, 400)
  const r = await fetch(meta.registration_endpoint, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ client_name: "E2E client", redirect_uris: [REDIRECT] }) })
  assert.equal(r.status, 201)
  clientId = (await r.json()).client_id
})

await check("authorization pages: no framing, no scripts, no redirect to an unregistered URI", async () => {
  const q = new URLSearchParams({ response_type: "code", client_id: clientId, redirect_uri: "https://evil.example/cb", code_challenge: challenge, code_challenge_method: "S256" })
  const r = await fetch(`${meta.authorization_endpoint}?${q}`, { redirect: "manual" })
  assert.equal(r.status, 400)
  assert.equal(r.headers.get("location"), null)
  const csp = r.headers.get("content-security-policy")
  assert.match(csp, /frame-ancestors 'none'/)
  assert.match(csp, /script-src 'none'/)
  assert.equal(r.headers.get("x-frame-options"), "DENY")
})

await check("a click on the page grants nothing: the code must be approved on the computer", async () => {
  const q = new URLSearchParams({ response_type: "code", client_id: clientId, redirect_uri: REDIRECT, code_challenge: challenge, code_challenge_method: "S256", state: "s" })
  const page = await fetch(`${meta.authorization_endpoint}?${q}`)
  const html = await page.text()
  const ck = page.headers.get("set-cookie").split(";")[0]
  assert.match(page.headers.get("set-cookie"), /HttpOnly; SameSite=Lax/)
  const req = /name="req" value="([0-9a-f]+)"/.exec(html)[1]
  const csrf = /name="csrf" value="([0-9a-f]+)"/.exec(html)[1]
  const action = /action="([^"]+)"/.exec(html)[1]
  // Without the browser's cookie, or with a forged csrf: refused.
  assert.equal((await post(`${origin}${action}`, { req, csrf, profile: "full", go: "yes" })).status, 400)
  assert.equal((await post(`${origin}${action}`, { req, csrf: "0".repeat(32), profile: "full", go: "yes" }, { cookie: ck })).status, 400)
  const c = await post(`${origin}${action}`, { req, csrf, profile: "full", go: "yes" }, { cookie: ck })
  const wait = `${origin}${c.headers.get("location")}`
  for (let i = 0; i < 3; i++) {
    const w = await fetch(wait, { headers: { cookie: ck } })
    assert.equal(w.headers.get("refresh"), "3", "still waiting for the computer")
    assert.doesNotMatch(await w.text(), /code=/)
  }
  const code = /remote approve (\d{3} \d{3})/.exec(await (await fetch(wait, { headers: { cookie: ck } })).text())[1].replace(" ", "")
  // The user says no on the computer.
  const d = await run("remote", "deny", code)
  assert.equal(d.code, 0, d.out + d.err)
  const back = await fetch(wait, { headers: { cookie: ck } })
  assert.match(back.headers.get("refresh"), /error=access_denied/)
})

await check("the whole OAuth flow, then tools/list and a call over the relay", async () => {
  const code = await authorizeAll("read")
  // The wrong verifier first: refused, and the code is spent.
  const bad = await post(meta.token_endpoint, { grant_type: "authorization_code", code, client_id: clientId, redirect_uri: REDIRECT, code_verifier: b64u(randomBytes(48)) })
  assert.equal(bad.status, 400)
  const code2 = await authorizeAll("read")
  const t = await post(meta.token_endpoint, { grant_type: "authorization_code", code: code2, client_id: clientId, redirect_uri: REDIRECT, code_verifier: verifier, resource: mcpUrl })
  assert.equal(t.status, 200)
  tokens = await t.json()
  assert.equal(tokens.token_type, "Bearer")
  assert.equal(tokens.expires_in, 3600)
  const again = await post(meta.token_endpoint, { grant_type: "authorization_code", code: code2, client_id: clientId, redirect_uri: REDIRECT, code_verifier: verifier })
  assert.equal(again.status, 400, "a code works once")
})

await check("…and the code used twice revoked what it gave: a new authorization", async () => {
  const r = await rpc(tokens.access_token, "initialize", { protocolVersion: "2025-06-18", capabilities: {}, clientInfo: { name: "e2e", version: "1" } })
  assert.equal(r.status, 401)
  const code = await authorizeAll("read")
  tokens = await (await post(meta.token_endpoint, { grant_type: "authorization_code", code, client_id: clientId, redirect_uri: REDIRECT, code_verifier: verifier })).json()
  const session = await initialized(tokens.access_token)
  const list = await rpc(tokens.access_token, "tools/list", {}, session)
  const names = list.json.result.tools.map(t => t.name)
  assert.ok(names.includes("get_status") && names.includes("read_messages"), names.join(","))
  assert.ok(!names.includes("send_message") && !names.includes("call"), "read only")
  const call = await rpc(tokens.access_token, "tools/call", { name: "get_status", arguments: {} }, session)
  assert.equal(call.json.result.isError ?? false, false, call.text)
  const send = await rpc(tokens.access_token, "tools/call", { name: "send_message", arguments: { chat_id: "!x", text: "no" } }, session)
  assert.equal(send.json.result.isError, true)
  const audit = readFileSync(join(data, "audit.log"), "utf8")
  assert.match(audit, /"access":"remote:E2E client"[^\n]*"tool":"get_status"/)
})

await check("refresh rotates; an old refresh token used again revokes the family", async () => {
  const r1 = tokens.refresh_token
  const t2 = await (await post(meta.token_endpoint, { grant_type: "refresh_token", refresh_token: r1, client_id: clientId })).json()
  assert.ok(t2.access_token && t2.refresh_token !== r1)
  assert.equal((await initialized(t2.access_token)).length > 0, true)
  const reuse = await post(meta.token_endpoint, { grant_type: "refresh_token", refresh_token: r1, client_id: clientId })
  assert.equal(reuse.status, 400)
  assert.equal((await rpc(t2.access_token, "initialize", {})).status, 401)
  assert.equal((await post(meta.token_endpoint, { grant_type: "refresh_token", refresh_token: t2.refresh_token, client_id: clientId })).status, 400)
})

await check("remote clients and remote revoke on the computer", async () => {
  const code = await authorizeAll("reply")
  tokens = await (await post(meta.token_endpoint, { grant_type: "authorization_code", code, client_id: clientId, redirect_uri: REDIRECT, code_verifier: verifier })).json()
  await initialized(tokens.access_token)
  const c = await run("remote", "clients")
  assert.match(c.out, /"client": "E2E client"/)
  assert.match(c.out, /"state": "active"/)
  const r = await run("remote", "revoke", "E2E client")
  assert.match(r.out, /Revoked: 1 access/)
  assert.equal((await rpc(tokens.access_token, "initialize", {})).status, 401)
})

await check("RFC 7009 revocation by the client", async () => {
  const code = await authorizeAll("read")
  tokens = await (await post(meta.token_endpoint, { grant_type: "authorization_code", code, client_id: clientId, redirect_uri: REDIRECT, code_verifier: verifier })).json()
  assert.equal((await post(`${issuer}/revoke`, { token: tokens.refresh_token, client_id: clientId })).status, 200)
  assert.equal((await rpc(tokens.access_token, "initialize", {})).status, 401)
})

await check("panic cuts the remote MCP; resume brings it back", async () => {
  const code = await authorizeAll("read")
  tokens = await (await post(meta.token_endpoint, { grant_type: "authorization_code", code, client_id: clientId, redirect_uri: REDIRECT, code_verifier: verifier })).json()
  await run("panic", "e2e")
  const r = await until("the remote MCP to stop", async () => { const x = await rpc(tokens.access_token, "initialize", {}); return x.status === 503 && x })
  assert.match(r.text, /stopped|isn't connected/)
  await until("the relay to see it gone", async () => (await rpc(tokens.access_token, "initialize", {})).text.includes("offline"))
  await run("resume")
  await until("reconnection", () => state().connected)
  await initialized(tokens.access_token)
})

await check("remote off: the relay answers 503 offline; an address nobody holds too", async () => {
  const off = await run("remote", "off")
  assert.equal(off.code, 0)
  await until("disconnection", async () => (await rpc(tokens.access_token, "initialize", {})).status === 503)
  const r = await fetch(`${origin}/u/${"f".repeat(32)}/mcp`, { method: "POST", body: "{}" })
  assert.equal(r.status, 503)
  assert.equal((await r.json()).error, "offline")
  const s = await run("remote", "status")
  assert.match(s.out, /Remote MCP: off/)
})

await check("the relay refuses a computer without a valid licence or signature", async () => {
  const { request } = await import("node:http")
  const status = headers => new Promise((res, rej) => {
    const r = request(`${origin}/connect`, { headers: { connection: "Upgrade", upgrade: "websocket", "sec-websocket-version": "13", "sec-websocket-key": randomBytes(16).toString("base64"), ...headers } })
    r.on("response", x => { x.resume(); res(x.statusCode) })
    r.on("upgrade", () => res(101))
    r.on("error", rej)
    r.end()
  })
  const key = b64u(randomBytes(32))
  assert.equal(await status({ "x-mosaik-key": key, "x-mosaik-time": String(Date.now()), "x-mosaik-sig": b64u(randomBytes(64)), "x-mosaik-licence": "x.y" }), 402)
  assert.equal(await status({ "x-mosaik-key": key, "x-mosaik-time": String(Date.now() - 10 * 60_000), "x-mosaik-sig": b64u(randomBytes(64)), "x-mosaik-licence": "x.y" }), 401)
})

await check("a licence renewed while the computer runs is the one shown at the next connection", async () => {
  const { createServer } = await import("node:http")
  const seen = []
  // A relay that cuts every connection: only the licence's end is looked at.
  const cut = createServer().on("upgrade", (q, socket) => {
    seen.push(JSON.parse(Buffer.from(String(q.headers["x-mosaik-licence"]).split(".")[0], "base64url")).e)
    if (seen.length === 1) licence(now + 7200)
    socket.destroy()
  })
  await new Promise(ok => cut.listen(0, "127.0.0.1", ok))
  writeFileSync(join(data, "remote.json"), JSON.stringify({ enabled: true, mode: "relay", relay: `http://127.0.0.1:${cut.address().port}` }))
  await until("a second connection", () => seen.length >= 2)
  cut.close()
  assert.deepEqual(seen.slice(0, 2), [now + 3600, now + 7200])
})

console.log(`\n${passed} passed${process.exitCode ? ", some FAILED" : ""}`)
if (process.exitCode) console.log("\n--- daemon log (end) ---\n" + dlog.slice(-3000) + "\n--- wrangler log (end) ---\n" + wlog.slice(-3000))
stop()
process.exit(process.exitCode || 0)
