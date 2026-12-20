// "My subscription" from end to end, nothing real: a stand-in for Stripe's API, the licence server
// under `wrangler dev` with a throwaway signing key, and mosaik-mcp built for them (its licence
// server and public key are set at build time). Plays: a paid MCP Agent trial turning on by
// itself, `mosaik-mcp account` (plan, trial, offer, next payment, email, devices, the licence key
// and where it goes in the app), `mosaik-mcp manage` (Stripe's page, back to a page of its own),
// the launch offer in the plans, the key over HTTP (full token only), the CLI's account, doctor
// and panic while a server runs on the same folder (through its control port: no lock), and
// offline.
//
//   node server/license/test/mcp-account-e2e.mjs
//
// Builds mosaik-mcp (debug) with LICENSE_SERVER and PREMIUM_PUBLIC_KEY set: the next normal
// `cargo build` builds it again without them.
import { spawn, execFileSync } from "node:child_process"
import { createServer } from "node:http"
import { mkdtempSync, writeFileSync, rmSync, readdirSync, readFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join, dirname, resolve } from "node:path"
import { fileURLToPath } from "node:url"
import assert from "node:assert/strict"

const here = dirname(fileURLToPath(import.meta.url))
const root = resolve(here, "..", "..", "..")
const crate = join(root, "rust", "mosaik-mcp")
const PORT = 9300 + Math.floor(Math.random() * 100)
const STRIPE_PORT = PORT + 200
const HTTP_PORT = PORT + 400
const origin = `http://127.0.0.1:${PORT}`
const now = Math.floor(Date.now() / 1000)
const trialEnd = now + 5 * 86400

// ---- Stripe stand-in ----
const sub = {
  id: "sub_e2e", status: "trialing", currency: "eur", trial_end: trialEnd, current_period_end: trialEnd,
  items: { data: [{ id: "si_e2e", price: { id: "price_mcp_am", unit_amount: 2500, currency: "eur", recurring: { interval: "month", interval_count: 1 } } }] },
  discounts: [{ id: "di_e2e", end: now + 85 * 86400, coupon: { id: "MCPAGENT50X3", percent_off: 50, name: "MCP Agent launch" } }],
  default_payment_method: { card: { fingerprint: "fp_e2e" } },
}
const session = {
  id: "cs_test_e2e", status: "complete", payment_status: "no_payment_required", mode: "subscription",
  metadata: { plan: "mcp_agent_monthly" }, customer: "cus_e2e", customer_details: { email: "e2e@example.org" },
}
const prices = Object.fromEntries([["price_mcp_pm", 1200, "month"], ["price_mcp_py", 12000, "year"], ["price_mcp_am", 2500, "month"], ["price_mcp_ay", 24000, "year"]]
  .map(([id, a, i]) => [id, { id, unit_amount: a, currency: "eur", recurring: { interval: i }, product: { name: id.includes("_a") ? "MCP Agent" : "MCP Pro" } }]))
let dataDir = null
/** The install ID the engine keeps in a data folder (its install-id file, wherever it is). */
function installOf(root) {
  if (!root) return null
  for (const e of readdirSync(root, { withFileTypes: true })) {
    const p = join(root, e.name)
    if (e.isFile() && e.name === "install-id") return readFileSync(p, "utf8").trim()
    if (e.isDirectory()) { const f = installOf(p); if (f) return f }
  }
  return null
}
const stripeCalls = []
const stripeServer = createServer((req, res) => {
  let data = ""
  req.on("data", c => (data += c))
  req.on("end", () => {
    const path = req.url.split("?")[0]
    const form = Object.fromEntries(new URLSearchParams(data))
    stripeCalls.push({ method: req.method, path, body: form })
    const send = (code, o) => { res.writeHead(code, { "content-type": "application/json" }); res.end(JSON.stringify(o)) }
    // Like Stripe's: the install that opened it (client_reference_id), read from the test's data.
    if (path === "/v1/checkout/sessions/cs_test_e2e") return send(200, { ...session, client_reference_id: installOf(dataDir), subscription: sub })
    if (path === "/v1/subscriptions/sub_e2e") return send(200, sub)
    if (path === "/v1/coupons/MCPAGENT50X3") return send(200, { id: "MCPAGENT50X3", valid: true, duration: "repeating", duration_in_months: 3, percent_off: 50 })
    const m = path.match(/^\/v1\/prices\/(\w+)$/)
    if (m && prices[m[1]]) return send(200, prices[m[1]])
    if (req.method === "POST" && path === "/v1/billing_portal/configurations") return send(200, { id: "bpc_e2e" })
    if (req.method === "POST" && path === "/v1/billing_portal/sessions") return send(200, { url: "https://billing.stripe.test/p_e2e" })
    send(404, { error: { message: "No such object" } })
  })
})
await new Promise(r => stripeServer.listen(STRIPE_PORT, "127.0.0.1", r))

// ---- The licence server ----
const kp = await crypto.subtle.generateKey({ name: "Ed25519" }, true, ["sign", "verify"])
const priv = Buffer.from(await crypto.subtle.exportKey("pkcs8", kp.privateKey)).toString("base64")
const pub = Buffer.from(await crypto.subtle.exportKey("raw", kp.publicKey)).toString("base64")
const dir = mkdtempSync(join(tmpdir(), "mosaik-e2e-"))
const conf = join(dir, "main.toml")
const day = d => new Date(Date.now() + d * 86400e3).toISOString().slice(0, 10)
writeFileSync(conf, `name = "mosaik-license-e2e"
main = ${JSON.stringify(join(root, "server", "license", "worker.js"))}
compatibility_date = "2026-11-01"
[[rules]]
type = "Text"
globs = ["**/*.txt"]
fallthrough = true
[[durable_objects.bindings]]
name = "LINK_RELAY"
class_name = "LinkRelay"
[[durable_objects.bindings]]
name = "REFERRALS_DO"
class_name = "Referrals"
[[durable_objects.bindings]]
name = "SEATS_DO"
class_name = "LicenceSeats"
[[migrations]]
tag = "v1"
new_sqlite_classes = ["LinkRelay", "Referrals", "LicenceSeats"]
[[kv_namespaces]]
binding = "LICENSES"
id = "test"
[vars]
ORIGIN = "${origin}"
TEST_MODE = "1"
STRIPE_API = "http://127.0.0.1:${STRIPE_PORT}"
STRIPE_SECRET = "sk_test_standin"
STRIPE_WEBHOOK = "whsec_standin"
SIGNING_KEY = "${priv}"
PRICES = '{}'
STRIPE_PRICE_MCP_PRO_MONTHLY = "price_mcp_pm"
STRIPE_PRICE_MCP_PRO_YEARLY = "price_mcp_py"
STRIPE_PRICE_MCP_AGENT_MONTHLY = "price_mcp_am"
STRIPE_PRICE_MCP_AGENT_YEARLY = "price_mcp_ay"
MCP_PROMO = '{"coupon": "MCPAGENT50X3", "plans": ["mcp_agent_monthly"], "from": "${day(-1)}", "until": "${day(30)}", "name": "launch", "title": {"en": "Launch offer"}}'
`)
let wlog = ""
let worker = null
const startWorker = async () => {
  worker = spawn("npx", ["--yes", "wrangler@4", "dev", "-c", conf, "--ip", "127.0.0.1", "--port", String(PORT),
    "--persist-to", join(dir, "state"), "--show-interactive-dev-session=false", "--log-level", "log"], { stdio: ["ignore", "pipe", "pipe"], detached: true })
  worker.stdout.on("data", d => (wlog += d))
  worker.stderr.on("data", d => (wlog += d))
  for (let i = 0; ; i++) {
    try { if ((await fetch(`${origin}/terms`)).ok) break } catch {}
    if (i > 120) { console.error(wlog); throw new Error("wrangler dev did not start") }
    await new Promise(r => setTimeout(r, 500))
  }
}
const stopWorker = () => { try { process.kill(-worker.pid, "SIGTERM") } catch {} }
let http = null
const stop = () => {
  stopWorker()
  try { if (http) process.kill(http.pid, "SIGTERM") } catch {}
  stripeServer.close()
  rmSync(dir, { recursive: true, force: true })
}
process.on("exit", stop)

// ---- mosaik-mcp, built for them ----
console.log("building mosaik-mcp for the local licence server…")
const target = process.env.CARGO_TARGET_DIR || join(crate, "target")
execFileSync("cargo", ["build", "--quiet"], { cwd: crate, stdio: "inherit", env: { ...process.env, LICENSE_SERVER: origin, PREMIUM_PUBLIC_KEY: pub } })
const bin = join(target, "debug", "mosaik-mcp")
await startWorker()

const data = join(dir, "mcp")
dataDir = data
// No browser opens (DISPLAY unset), nothing else reached.
const env = { ...process.env, DISPLAY: "", WAYLAND_DISPLAY: "", MOSAIK_MCP_TOKEN: "main-token-e2e-0123456789", MOSAIK_MCP_READ_TOKEN: "read-token-e2e-0123456789", RUST_LOG: "warn", MOSAIK_MCP_LANG: "en",
  // No keyring: the install ID is the install-id file's, read by the Stripe stand-in.
  MOSAIK_MCP_NO_KEYRING: "1" }
delete env.DISPLAY
delete env.WAYLAND_DISPLAY
// Asynchronous: the Stripe stand-in answers from this same process while the command runs.
const runIn = (lang, ...args) => new Promise(resolve => {
  const c = spawn(bin, ["--data-dir", data, ...args], { env: { ...env, MOSAIK_MCP_LANG: lang }, stdio: ["ignore", "pipe", "pipe"] })
  let out = "", err = ""
  c.stdout.on("data", d => (out += d))
  c.stderr.on("data", d => (err += d))
  const timer = setTimeout(() => c.kill("SIGKILL"), 90_000)
  c.on("close", code => { clearTimeout(timer); resolve({ code, out, err }) })
})
const run = (...args) => runIn("en", ...args)
const toolJson = async (tool, args) => {
  const r = await run("tool", tool, JSON.stringify(args))
  let json = null
  try { json = JSON.parse(r.out) } catch {}
  return { ...r, json }
}

let passed = 0
async function check(name, fn) {
  try { await fn(); passed++; console.log(`ok   ${name}`) } catch (e) { console.log(`FAIL ${name}\n     ${e.message}`); process.exitCode = 1 }
}

await check("Free: account says so, with the discovery pack, the offer and how to upgrade", async () => {
  const r = await run("account")
  assert.equal(r.code, 0, r.out + r.err)
  assert.match(r.out, /MCP plan\s+Free/)
  assert.match(r.out, /no paid plan on this computer/)
  assert.match(r.out, /Offer\s+Launch offer \(MCP Agent\): 12\.50 €\/month for the first 3 months, then 25 €\/month \(7 days free first\), until /)
  assert.match(r.out, /mosaik-mcp upgrade/)
  assert.doesNotMatch(r.out, /Licence key/)
})

await check("the plans list the launch offer while it runs", async () => {
  const r = await toolJson("plan", { action: "plans" })
  assert.match(r.json?.offer || "", /^Launch offer \(MCP Agent\): 12\.50 €\/month for the first 3 months, then 25 €\/month/, r.out)
  const agent = r.json.plans.find(p => p.id === "mcp_agent_monthly")
  assert.equal(agent.promo.firstAmount, 1250)
})

await check("a paid MCP Agent trial turns on by itself (the purchase waiting is claimed)", async () => {
  writeFileSync(join(data, "purchase.json"), JSON.stringify({ plan: "mcp_agent_monthly", session: "cs_test_e2e", url: "https://checkout.stripe.test/cs_test_e2e", at: Date.now() }))
  const r = await toolJson("plan", { action: "status" })
  assert.equal(r.json?.purchase?.state, "active", r.out + r.err)
  assert.equal(r.json.plan.plan, "MCP Agent")
})

let key = ""
await check("mosaik-mcp account: plan, trial, offer, next payment, email, devices, the key and where it goes", async () => {
  const r = await run("account")
  assert.equal(r.code, 0, r.out + r.err)
  assert.match(r.out, /MCP plan\s+MCP Agent/)
  assert.match(r.out, /App plan\s+Mosaik App Premium \(included\)/)
  assert.match(r.out, /Status\s+free trial until /)
  assert.match(r.out, /Price\s+25 €\/month/)
  assert.match(r.out, /Offer\s+-50 % until /)
  assert.match(r.out, /Next payment\s+about 12\.50 € on /)
  assert.match(r.out, /Account email\s+e2e@example\.org/)
  assert.match(r.out, /Devices\s+1 of 3/)
  key = (r.out.match(/[A-Z0-9]{5}-[A-Z0-9]{5}-[A-Z0-9]{5}-[A-Z0-9]{5}/) || [""])[0]
  assert.ok(key, "the licence key is shown")
  assert.match(r.out, /Settings → Mosaik Plus & Premium → I have a licence key → Unlock/)
  assert.match(r.out, /Settings → Premium → "Licence key or beta code" → Activate/)
  assert.match(r.out, /Manage\s+https:\/\/billing\.stripe\.test\/p_e2e/)
  assert.ok(!r.out.includes("cus_e2e") && !r.out.includes("sub_e2e"), "no Stripe IDs")
})

await check("mosaik-mcp account in French: the labels, the dates, the prices and the app's own menus in French", async () => {
  const r = await runIn("fr", "account")
  assert.equal(r.code, 0, r.out + r.err)
  assert.match(r.out, /Votre abonnement mosaik-mcp/)
  assert.match(r.out, /Offre MCP\s+MCP Agent/)
  assert.match(r.out, /Offre de l'appli\s+Mosaik App Premium \(inclus\)/)
  assert.match(r.out, /État\s+essai gratuit jusqu'au \d+(er)? [a-zéû]+ \d{4}/)
  assert.match(r.out, /Prix\s+25 €\/mois/)
  assert.match(r.out, /Prochain paiement\s+environ 12,50 € le /)
  assert.match(r.out, /Appareils\s+1 sur 3/)
  assert.ok(r.out.includes(key), "the same key")
  assert.match(r.out, /Réglages → Mosaik Plus et Premium → J’ai une clé de licence → Débloquer/)
  assert.match(r.out, /Réglages → Premium → « Clé de licence ou code bêta » → Activer/)
})

await check("the AI gets English whatever the system's language", async () => {
  const r = await runIn("de", "tool", "plan", JSON.stringify({ action: "account", show_key: true }))
  const j = JSON.parse(r.out)
  assert.match(j.status, /^free trial until /, r.out)
  assert.match(j.use_the_key, /I have a licence key/)
})

await check("the plan tool's default on a paid plan is the account", async () => {
  const r = await toolJson("plan", {})
  assert.equal(r.json?.mcp_plan, "MCP Agent", r.out)
  // The key goes into an AI's conversation only when asked for.
  assert.ok(!r.out.includes(key) && !r.out.includes("billing.stripe.test"), r.out)
  const k = await toolJson("plan", { action: "account", show_key: true })
  assert.equal(k.json.licence_key, key)
})

await check("mosaik-mcp manage: Stripe's page, coming back to mosaik-mcp's own page", async () => {
  const before = stripeCalls.length
  const r = await run("manage")
  assert.equal(r.code, 0, r.out + r.err)
  assert.match(r.out, /https:\/\/billing\.stripe\.test\/p_e2e/)
  const form = stripeCalls.slice(before).find(c => c.path === "/v1/billing_portal/sessions").body
  assert.match(form.return_url, /\/back\?lang=[a-z]{2}&from=mcp$/)
})

await check("over HTTP: the key with the full token only; read-only and limited tokens don't get it", async () => {
  const lim = await run("token", "create", "limited", "--write", "--tools", "plan,get_status")
  const limited = (lim.out.match(/Token \(shown only once\): (\S+)/) || [])[1]
  assert.ok(limited, lim.out + lim.err)
  // The token keeps its own tool list (the CLI's --tools profile used to take it: a token with every tool).
  assert.match(lim.out, /"tools": \[\s*"plan",\s*"get_status"\s*\]/, lim.out)
  http = spawn(bin, ["--data-dir", data, "http", `127.0.0.1:${HTTP_PORT}`], { env, stdio: ["ignore", "ignore", "pipe"] })
  let herr = ""
  http.stderr.on("data", d => (herr += d))
  const call = async (token, tool, args) => {
    const r = await fetch(`http://127.0.0.1:${HTTP_PORT}/v1/tools/${tool}`, { method: "POST", headers: { authorization: `Bearer ${token}`, "content-type": "application/json" }, body: JSON.stringify(args) })
    return { status: r.status, text: await r.text() }
  }
  for (let i = 0; ; i++) {
    try { if ((await fetch(`http://127.0.0.1:${HTTP_PORT}/health`)).ok) break } catch {}
    if (i > 120) throw new Error("http didn't start: " + herr)
    await new Promise(r => setTimeout(r, 250))
  }
  const full = await call(env.MOSAIK_MCP_TOKEN, "plan", { action: "account", show_key: true })
  assert.ok(full.text.includes(key), `full token: ${full.status} ${full.text.slice(0, 300)}`)
  const ro = await call(env.MOSAIK_MCP_READ_TOKEN, "plan", { action: "account", show_key: true })
  assert.ok(!ro.text.includes(key), "read-only token")
  const li = await call(limited, "plan", { action: "account", show_key: true })
  assert.ok(!li.text.includes(key) && li.text.includes("hidden: the user sees it"), `limited token: ${li.text.slice(0, 300)}`)
  const man = await call(limited, "plan", { action: "manage" })
  assert.ok(!man.text.includes("billing.stripe.test"), "no Stripe page for a limited token")
})

await check("while a server runs on the folder: account, doctor, panic and resume go through it (no lock), and it keeps serving", async () => {
  const t0 = Date.now()
  const a = await run("account")
  assert.equal(a.code, 0, a.out + a.err)
  assert.ok(a.out.includes(key), "account through the running server shows the key (the user's own terminal)")
  const d = await run("doctor")
  assert.ok(/plan/.test(d.out), d.out + d.err)
  const p = await run("panic", "e2e")
  assert.equal(p.code, 0, p.out + p.err)
  assert.equal((await run("resume")).code, 0)
  for (const r of [a, d, p]) assert.doesNotMatch((r.out || "") + (r.err || ""), /database is locked|another mosaik-mcp already runs/i)
  assert.ok(Date.now() - t0 < 120_000, "quick")
  const st = await fetch(`http://127.0.0.1:${HTTP_PORT}/v1/tools/get_status`, { method: "POST", headers: { authorization: `Bearer ${env.MOSAIK_MCP_TOKEN}`, "content-type": "application/json" }, body: "{}" })
  assert.equal(st.status, 200)
  assert.equal(http.exitCode, null, "the server still runs")
  process.kill(http.pid, "SIGTERM")
  http = null
  await new Promise(r => setTimeout(r, 1000))
})

await check("offline: what this computer knows, said plainly", async () => {
  stopWorker()
  await new Promise(r => setTimeout(r, 1500))
  const r = await run("account")
  assert.match(r.out, /can't be reached/, r.out + r.err)
  assert.match(r.out, /works on this computer until /)
  assert.ok(r.out.includes(key), "the key is still shown")
  const m = await run("manage")
  assert.notEqual(m.code, 0)
  assert.match(m.err + m.out, /can't be reached/)
})

console.log(`\n${passed} passed${process.exitCode ? ", some FAILED" : ""}`)
if (process.exitCode) console.log("\n--- wrangler log (end) ---\n" + wlog.slice(-3000))
stop()
process.exit(process.exitCode || 0)
