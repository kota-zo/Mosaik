// The REST API by resources and the Node SDK (packaging/sdk-node), against a real `mosaik-mcp http`
// on an empty data folder: nothing is signed in, nothing is sent. Checks the OpenAPI document, the
// answers and their shape, the errors (route, method, body, plan), Idempotency-Key replays, the
// events journal, and the webhook signature check.
//
//   cargo build && node rust/mosaik-mcp/packaging/sdk-test.mjs [path/to/mosaik-mcp]
import { spawn } from "node:child_process"
import { mkdtempSync, rmSync } from "node:fs"
import { tmpdir } from "node:os"
import { join, dirname } from "node:path"
import { fileURLToPath } from "node:url"
import { createHmac, randomBytes } from "node:crypto"
import assert from "node:assert/strict"
import { Mosaik, MosaikError, verifyWebhook } from "./sdk-node/index.js"

const here = dirname(fileURLToPath(import.meta.url))
const bin = process.argv[2] || join(here, "..", "target", "debug", process.platform === "win32" ? "mosaik-mcp.exe" : "mosaik-mcp")
const dir = mkdtempSync(join(tmpdir(), "mosaik-sdk-"))
const port = 20000 + Math.floor(Math.random() * 20000)
const token = randomBytes(24).toString("hex")
const server = spawn(bin, ["--data-dir", dir, "http", `127.0.0.1:${port}`], {
  env: { ...process.env, MOSAIK_MCP_TOKEN: token, MOSAIK_MCP_READ_TOKEN: randomBytes(24).toString("hex"), MOSAIK_MCP_NO_KEYRING: "1", MOSAIK_MCP_LANG: "en" },
  stdio: ["ignore", "ignore", "pipe"],
})
let log = ""
server.stderr.on("data", (d) => (log += d))
const baseUrl = `http://127.0.0.1:${port}`
let ok = 0
const step = (name) => { ok++; console.log(`ok ${ok} - ${name}`) }

try {
  for (let i = 0; ; i++) {
    try { if ((await fetch(`${baseUrl}/health`)).ok) break } catch {}
    if (i > 100) throw new Error("the server didn't start:\n" + log)
    await new Promise((r) => setTimeout(r, 100))
  }
  const mosaik = new Mosaik({ token, baseUrl, retries: 0 })

  // No token: 401.
  assert.equal((await fetch(`${baseUrl}/v1/accounts`)).status, 401)
  step("a request without the token is refused")

  // The OpenAPI document: costs nothing, names every operation once.
  const spec = await mosaik.openapi()
  assert.equal(spec.openapi, "3.1.0")
  const ops = Object.values(spec.paths).flatMap((p) => Object.values(p).map((o) => o.operationId))
  assert.equal(new Set(ops).size, ops.length)
  for (const op of ["listAccounts", "listChats", "sendMessage", "createWebhook", "listEvents", "startCall"]) assert.ok(ops.includes(op), op)
  assert.deepEqual(spec.paths["/v1/chats/{chat_id}/messages"].post.requestBody.content["application/json"].schema.required, ["text"])
  assert.ok(spec.webhooks.event.post)
  step(`OpenAPI 3.1: ${ops.length} operations, request bodies from the tools`)

  // Errors that need no plan: unknown route, wrong method, a body that isn't JSON.
  let r = await fetch(`${baseUrl}/v1/nothing`, { headers: { authorization: `Bearer ${token}` } })
  assert.equal(r.status, 404)
  assert.equal((await r.json()).error.code, "not_found")
  r = await fetch(`${baseUrl}/v1/chats/x`, { method: "PUT", headers: { authorization: `Bearer ${token}` } })
  assert.equal(r.status, 405)
  assert.equal((await r.json()).error.code, "method_not_allowed")
  r = await fetch(`${baseUrl}/v1/chats/x/messages`, { method: "POST", headers: { authorization: `Bearer ${token}`, "content-type": "application/json" }, body: "[1]" })
  assert.equal(r.status, 400)
  r = await fetch(`${baseUrl}/v1/webhooks`, { method: "POST", headers: { authorization: `Bearer ${token}`, "content-type": "application/json" }, body: JSON.stringify({ types: ["message.*"] }) })
  assert.equal((await r.json()).error.message, "The body needs url.")
  r = await fetch(`${baseUrl}/v1/chats/x/messages/y`, { method: "PATCH", headers: { authorization: `Bearer ${token}`, "content-type": "application/json" }, body: JSON.stringify({ text: "a", action: "delete" }) })
  assert.equal(r.status, 400, "a field of another action is refused")
  step("errors: 404, 405, 400 in one shape")

  // Free: the REST API runs on the 10 trial runs, then says which plan does it.
  const accounts = await mosaik.accounts.list()
  assert.ok(Array.isArray(accounts.data.not_connected), "the networks to connect")
  assert.match(accounts.notes[0], /9 of 10/)
  const chats = await mosaik.chats.list({ limit: 5 })
  assert.deepEqual(chats.data.chats, [])
  step("accounts and chats answer {data}")

  const events = await mosaik.events.list({ after: 0 })
  assert.ok(Array.isArray(events.data.events))
  assert.equal(typeof events.data.latest_seq, "number")
  assert.equal(events.next.after, events.data.next_after)
  step("the events journal pages with next.after")

  // The same key twice: the first answer again, the request run once.
  const key = "test-" + randomBytes(4).toString("hex")
  const a = await fetch(`${baseUrl}/v1/chats/nope/read`, { method: "POST", headers: { authorization: `Bearer ${token}`, "idempotency-key": key } })
  const first = await a.json()
  const b = await fetch(`${baseUrl}/v1/chats/nope/read`, { method: "POST", headers: { authorization: `Bearer ${token}`, "idempotency-key": key } })
  assert.equal(a.status, 404, "an unknown chat")
  assert.equal(b.status, a.status)
  assert.equal(b.headers.get("idempotent-replayed"), "true")
  assert.deepEqual(await b.json(), first)
  const c = await fetch(`${baseUrl}/v1/chats/other/read`, { method: "POST", headers: { authorization: `Bearer ${token}`, "idempotency-key": key } })
  assert.equal((await c.json()).error.code, "idempotency_mismatch")
  step(`Idempotency-Key: replayed (${a.status}), another request with it refused`)

  // Until the trial runs are used up: 402 plan_required, with the plan in details.
  let refused
  for (let i = 0; i < 12 && !refused; i++) {
    try { await mosaik.chats.list() } catch (e) { refused = e }
  }
  assert.ok(refused instanceof MosaikError, "the trial runs end")
  assert.equal(refused.status, 402)
  assert.equal(refused.code, "plan_required")
  assert.ok(refused.details, "the plan that does it")
  step("after the trial runs: 402 plan_required")

  // Connection links: MCP Pro; reading the plan takes no trial run.
  await assert.rejects(mosaik.accounts.connectLink({ network: "whatsapp" }), (e) => e.status === 402 && e.code === "plan_required")
  assert.deepEqual((await mosaik.accounts.connectLinks()).data.links, [])
  r = await fetch(`${baseUrl}/connect/cl_nothing/info`)
  assert.equal(r.status, 410)
  r = await fetch(`${baseUrl}/connect/cl_nothing`)
  assert.match(r.headers.get("content-security-policy"), /script-src 'nonce-/)
  assert.equal(r.headers.get("referrer-policy"), "no-referrer")
  step("connection links: 402 on Free, an unknown link is gone, the page is locked down")

  // The webhook signature, as mosaik-mcp makes it (events.rs).
  const secret = "whsec_test", body = JSON.stringify({ seq: 1, type: "message.received", data: {} })
  const t = Math.floor(Date.now() / 1000)
  const header = `t=${t},v1=${createHmac("sha256", secret).update(`${t}.${body}`).digest("hex")}`
  assert.ok(verifyWebhook(secret, header, body))
  assert.ok(verifyWebhook(secret, header, Buffer.from(body)))
  assert.ok(!verifyWebhook(secret, header, body + " "))
  assert.ok(!verifyWebhook("other", header, body))
  assert.ok(!verifyWebhook(secret, header.replace(`t=${t}`, `t=${t - 3600}`), body))
  step("verifyWebhook: good, changed body, wrong secret, too old")

  console.log(`all ${ok} passed`)
} finally {
  server.kill()
  rmSync(dir, { recursive: true, force: true })
}
