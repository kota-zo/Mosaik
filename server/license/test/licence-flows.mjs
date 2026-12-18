// Plays the paid licence, Stripe webhook and flood-limit journeys against `wrangler dev` (local,
// nothing deployed).
//   node server/license/test/licence-flows.mjs
// Starts a stand-in for Stripe's API on 127.0.0.1 and a local Worker with a throwaway signing key,
// low daily limits and TEST_MODE=1 (the clock moves through the x-test-now header).
import { spawn } from "node:child_process"
import { createServer } from "node:http"
import { mkdtempSync, writeFileSync, rmSync } from "node:fs"
import { tmpdir } from "node:os"
import { join, dirname, resolve } from "node:path"
import { fileURLToPath } from "node:url"
import { createHmac, createHash } from "node:crypto"
import assert from "node:assert/strict"

const here = dirname(fileURLToPath(import.meta.url))
const workerMain = resolve(here, "..", "worker.js")
const DAY = 86400e3
const PORT = 8990 + Math.floor(Math.random() * 100)
const STRIPE_PORT = PORT + 200
const WEBHOOK_SECRET = "webhook-test-standin"
const T0 = Date.UTC(2027, 0, 10, 12)
const hex = n => Array.from(crypto.getRandomValues(new Uint8Array(n)), b => b.toString(16).padStart(2, "0")).join("")

// ---- Stripe stand-in ----
const INSTALL_LIFE = hex(16), INSTALL_T1 = hex(16), INSTALL_T2 = hex(16), INSTALL_NG = hex(16)
const INSTALL_MCP1 = hex(16), INSTALL_MCP2 = hex(16), INSTALL_MCP3 = hex(16), INSTALL_MCP4 = hex(16), INSTALL_EXP = hex(16), INSTALL_ACC = hex(16), INSTALL_DONE = hex(16), INSTALL_REF = hex(16), INSTALL_PRE = hex(16), INSTALL_DIS = hex(16), INSTALL_DUE = hex(16), INSTALL_HOOK = hex(16)
// Refunds and chargebacks: a charge → its invoice → its subscription.
const charges = {
  ch_ref: { id: "ch_ref", invoice: "in_ref", amount: 1200, amount_refunded: 1200, refunded: true },
  ch_pre: { id: "ch_pre", invoice: "in_pre", amount: 1200, amount_refunded: 1200, refunded: true },
  ch_part: { id: "ch_part", invoice: "in_ref", amount: 1200, amount_refunded: 200, refunded: false },
  ch_dis: { id: "ch_dis", invoice: "in_dis", amount: 1200, amount_refunded: 0, refunded: false },
}
const invoices = { in_ref: { id: "in_ref", subscription: "sub_ref" }, in_pre: { id: "in_pre", subscription: "sub_pre" }, in_dis: { id: "in_dis", subscription: "sub_dis" } }
// Stripe failing to end a subscription once (an outage): the event must come back.
let failDeletes = 0
const end = Math.floor(Date.now() / 1000) + 30 * 86400
const endFar = Math.floor(T0 / 1000) + 400 * 86400
const subs = {
  sub_t1: { id: "sub_t1", status: "trialing", current_period_end: end, default_payment_method: { card: { fingerprint: "fp_same" } } },
  sub_t2: { id: "sub_t2", status: "trialing", current_period_end: end, default_payment_method: { card: { fingerprint: "fp_same" } } },
  sub_w: { id: "sub_w", status: "active", current_period_end: end },
  // mosaik-mcp: a trial, the same card's second trial, a paid plan later moved to MCP Agent.
  sub_mcp1: { id: "sub_mcp1", status: "trialing", current_period_end: endFar, items: { data: [{ id: "si_mcp1", price: { id: "price_mcp_pm" } }] }, default_payment_method: { card: { fingerprint: "fp_mcp" } } },
  sub_mcp4: { id: "sub_mcp4", status: "trialing", current_period_end: endFar, items: { data: [{ id: "si_mcp4", price: { id: "price_mcp_pm" } }] }, default_payment_method: { card: { fingerprint: "fp_other" } } },
  sub_mcp2: { id: "sub_mcp2", status: "trialing", current_period_end: endFar, items: { data: [{ id: "si_mcp2", price: { id: "price_mcp_am" } }] }, default_payment_method: { card: { fingerprint: "fp_mcp" } } },
  sub_ref: { id: "sub_ref", status: "active", current_period_end: endFar, items: { data: [{ id: "si_ref", price: { id: "price_mcp_pm" } }] }, default_payment_method: { card: { fingerprint: "fp_ref" } } },
  sub_pre: { id: "sub_pre", status: "active", current_period_end: endFar, items: { data: [{ id: "si_pre", price: { id: "price_mcp_pm" } }] }, default_payment_method: { card: { fingerprint: "fp_pre" } } },
  sub_dis: { id: "sub_dis", status: "active", current_period_end: endFar, items: { data: [{ id: "si_dis", price: { id: "price_mcp_pm" } }] }, default_payment_method: { card: { fingerprint: "fp_dis" } } },
  // Unpaid for 10 days: Stripe has already moved its period on.
  sub_due: { id: "sub_due", status: "past_due", current_period_start: Math.floor(Date.now() / 1000) - 10 * 86400, current_period_end: Math.floor(Date.now() / 1000) + 20 * 86400, items: { data: [{ id: "si_due", price: { id: "price_mcp_pm" } }] }, default_payment_method: { card: { fingerprint: "fp_due" } } },
  sub_hook: { id: "sub_hook", status: "active", current_period_end: endFar, items: { data: [{ id: "si_hook", price: { id: "price_mcp_pm" } }] }, default_payment_method: { card: { fingerprint: "fp_hook" } } },
  sub_mcpdone: { id: "sub_mcpdone", status: "active", current_period_end: endFar, items: { data: [{ id: "si_mcpdone", price: { id: "price_mcp_py" } }] }, default_payment_method: { card: { fingerprint: "fp_done" } } },
  sub_mcp3: { id: "sub_mcp3", status: "active", current_period_end: endFar, items: { data: [{ id: "si_mcp3", price: { id: "price_mcp_py" } }] }, default_payment_method: { card: { fingerprint: "fp_mcp3" } } },
  // mosaik-mcp's "my subscription": MCP Agent in its trial, with the launch offer, cancellation asked.
  sub_acc: { id: "sub_acc", status: "trialing", currency: "eur", trial_end: endFar - 360 * 86400, current_period_end: endFar, cancel_at_period_end: true,
    items: { data: [{ id: "si_acc", price: { id: "price_mcp_am", unit_amount: 2500, currency: "eur", recurring: { interval: "month", interval_count: 1 } } }] },
    discounts: [{ id: "di_1", end: endFar - 300 * 86400, coupon: { id: "MCPAGENT50X3", percent_off: 50, name: "MCP Agent launch" } }] },
  sub_ng: { id: "sub_ng", status: "active", current_period_end: end, items: { data: [{ id: "si_ng", price: { id: "price_mc" } }] },
    default_payment_method: { card: { fingerprint: "fp_ng", country: "NG" } } },
}
const sessions = {
  // Paid on the same Stripe account, but not through this Worker's checkout (a payment link).
  cs_test_other: { id: "cs_test_other", status: "complete", payment_status: "paid", mode: "payment", metadata: {}, customer: "cus_x" },
  cs_test_life: { id: "cs_test_life", status: "complete", payment_status: "paid", mode: "payment", metadata: { plan: "premium_lifetime" }, client_reference_id: INSTALL_LIFE, customer: "cus_1" },
  cs_test_t1: { id: "cs_test_t1", status: "complete", payment_status: "no_payment_required", mode: "subscription", metadata: { plan: "premium_monthly" }, client_reference_id: INSTALL_T1, customer: "cus_2", subscription: "sub_t1" },
  cs_test_ng: { id: "cs_test_ng", status: "complete", payment_status: "paid", mode: "subscription", metadata: { plan: "premium_monthly", region: "c" }, client_reference_id: INSTALL_NG, customer: "cus_ng", subscription: "sub_ng" },
  cs_test_mcp1: { id: "cs_test_mcp1", status: "complete", payment_status: "no_payment_required", mode: "subscription", metadata: { plan: "mcp_pro_monthly" }, client_reference_id: INSTALL_MCP1, customer: "cus_m1", subscription: "sub_mcp1", customer_details: { email: "a@example.org" } },
  cs_test_mcp2: { id: "cs_test_mcp2", status: "complete", payment_status: "no_payment_required", mode: "subscription", metadata: { plan: "mcp_agent_monthly" }, client_reference_id: INSTALL_MCP2, customer: "cus_m2", subscription: "sub_mcp2", customer_details: { email: "b@example.org" } },
  cs_test_mcp4: { id: "cs_test_mcp4", status: "complete", payment_status: "no_payment_required", mode: "subscription", metadata: { plan: "mcp_pro_monthly" }, client_reference_id: INSTALL_MCP4, customer: "cus_m4", subscription: "sub_mcp4", customer_details: { email: " A@Example.org " } },
  cs_test_ref: { id: "cs_test_ref", status: "complete", payment_status: "paid", mode: "subscription", metadata: { plan: "mcp_pro_monthly" }, client_reference_id: INSTALL_REF, customer: "cus_ref", subscription: "sub_ref", customer_details: { email: "ref@example.org" } },
  cs_test_pre: { id: "cs_test_pre", status: "complete", payment_status: "paid", mode: "subscription", metadata: { plan: "mcp_pro_monthly" }, client_reference_id: INSTALL_PRE, customer: "cus_pre", subscription: "sub_pre", customer_details: { email: "pre@example.org" } },
  cs_test_due: { id: "cs_test_due", status: "complete", payment_status: "paid", mode: "subscription", metadata: { plan: "mcp_pro_monthly" }, client_reference_id: INSTALL_DUE, customer: "cus_due", subscription: "sub_due", customer_details: { email: "due@example.org" } },
  cs_test_hook: { id: "cs_test_hook", status: "complete", payment_status: "paid", mode: "subscription", metadata: { plan: "mcp_pro_monthly" }, client_reference_id: INSTALL_HOOK, customer: "cus_hook", subscription: "sub_hook", customer_details: { email: "hook@example.org" } },
  cs_test_dis: { id: "cs_test_dis", status: "complete", payment_status: "paid", mode: "subscription", metadata: { plan: "mcp_pro_monthly" }, client_reference_id: INSTALL_DIS, customer: "cus_dis", subscription: "sub_dis", customer_details: { email: "dis@example.org" } },
  cs_test_mcpdone: { id: "cs_test_mcpdone", status: "complete", payment_status: "paid", mode: "subscription", metadata: { plan: "mcp_pro_yearly" }, client_reference_id: INSTALL_DONE, customer: "cus_done", subscription: "sub_mcpdone", customer_details: { email: "done@example.org" } },
  cs_test_mcp3: { id: "cs_test_mcp3", status: "complete", payment_status: "paid", mode: "subscription", metadata: { plan: "mcp_pro_yearly" }, client_reference_id: INSTALL_MCP3, customer: "cus_m3", subscription: "sub_mcp3", customer_details: { email: "c@example.org" } },
  cs_test_open: { id: "cs_test_open", status: "open", payment_status: "unpaid", mode: "subscription", metadata: { plan: "mcp_pro_monthly" }, client_reference_id: INSTALL_EXP, customer: null },
  cs_test_expired: { id: "cs_test_expired", status: "expired", payment_status: "unpaid", mode: "subscription", metadata: { plan: "mcp_pro_monthly" }, client_reference_id: INSTALL_EXP, customer: null },
  cs_test_acc: { id: "cs_test_acc", status: "complete", payment_status: "no_payment_required", mode: "subscription", metadata: { plan: "mcp_agent_monthly" }, client_reference_id: INSTALL_ACC, customer: "cus_acc", subscription: "sub_acc", customer_details: { email: "acc@example.org" } },
  cs_test_t2: { id: "cs_test_t2", status: "complete", payment_status: "no_payment_required", mode: "subscription", metadata: { plan: "premium_monthly" }, client_reference_id: INSTALL_T2, customer: "cus_3", subscription: "sub_t2" },
}
// A lifetime price still in PRICES (as it was before): it must not be sold any more.
const prices = {
  price_m: { id: "price_m", unit_amount: 499, currency: "eur", recurring: { interval: "month" }, product: { name: "Premium" },
    currency_options: { eur: { unit_amount: 499 }, usd: { unit_amount: 599 }, chf: { unit_amount: 590 } } },
  price_l: { id: "price_l", unit_amount: 9900, currency: "eur", recurring: null, product: { name: "Premium lifetime" } },
  // Group "c"'s price (lower-middle and low-income countries): dollars only.
  price_mc: { id: "price_mc", unit_amount: 209, currency: "usd", recurring: { interval: "month" }, product: { name: "Premium" } },
  price_mcp_pm: { id: "price_mcp_pm", unit_amount: 1200, currency: "eur", recurring: { interval: "month" }, product: { id: "prod_mcp_pro", name: "MCP Pro" } },
  price_mcp_py: { id: "price_mcp_py", unit_amount: 12000, currency: "eur", recurring: { interval: "year" }, product: { id: "prod_mcp_pro", name: "MCP Pro" } },
  price_mcp_am: { id: "price_mcp_am", unit_amount: 2500, currency: "eur", recurring: { interval: "month" }, product: { id: "prod_mcp_agent", name: "MCP Agent" } },
  price_mcp_ay: { id: "price_mcp_ay", unit_amount: 24000, currency: "eur", recurring: { interval: "year" }, product: { id: "prod_mcp_agent", name: "MCP Agent" } },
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
    let m = path.match(/^\/v1\/checkout\/sessions\/(\w+)\/expire$/)
    if (m && req.method === "POST") {
      if (sessions[m[1]]) sessions[m[1]].status = "expired"
      return send(200, { id: m[1], status: "expired" })
    }
    m = path.match(/^\/v1\/checkout\/sessions\/(\w+)$/)
    if (m && sessions[m[1]]) {
      const s = { ...sessions[m[1]] }
      if (typeof s.subscription === "string") s.subscription = subs[s.subscription]
      return send(200, s)
    }
    if (path === "/v1/coupons/XMAS") return send(200, { id: "XMAS", valid: true, duration: "repeating", duration_in_months: 3, percent_off: 50 })
    if (path === "/v1/coupons/MCPAGENT50X3") return send(200, { id: "MCPAGENT50X3", valid: true, duration: "repeating", duration_in_months: 3, percent_off: 50, applies_to: { products: ["prod_mcp_agent"] } })
    m = path.match(/^\/v1\/prices\/(\w+)$/)
    if (m && prices[m[1]]) return send(200, prices[m[1]])
    if (req.method === "POST" && path === "/v1/billing_portal/configurations") return send(200, { id: `bpc_${stripeCalls.length}` })
    if (req.method === "POST" && path === "/v1/billing_portal/sessions") return send(200, { url: "https://billing.stripe.test/p" })
    // Stripe's 400 for a checkout with both a coupon and promotion codes.
    if (req.method === "POST" && path === "/v1/checkout/sessions" && form.allow_promotion_codes && Object.keys(form).some(k => k.startsWith("discounts["))) {
      return send(400, { error: { message: "You may only specify one of these parameters: allow_promotion_codes, discounts." } })
    }
    if (req.method === "POST" && path === "/v1/checkout/sessions") {
      // mosaik-mcp's checkouts: a session of their own (closed by /checkout/expire).
      if (/^mcp_/.test(form["metadata[plan]"] || "")) {
        const id = `cs_test_mcpnew${stripeCalls.length}`
        sessions[id] = { id, status: "open", payment_status: "unpaid", mode: "subscription", metadata: { plan: form["metadata[plan]"] }, client_reference_id: form.client_reference_id, customer: null }
        return send(200, { id, url: `https://checkout.stripe.test/${id}` })
      }
      return send(200, { id: "cs_test_new", url: "https://checkout.stripe.test/cs_test_new" })
    }
    m = path.match(/^\/v1\/charges\/(\w+)$/)
    if (m && charges[m[1]]) return send(200, charges[m[1]])
    m = path.match(/^\/v1\/invoices\/(\w+)$/)
    if (m && invoices[m[1]]) return send(200, invoices[m[1]])
    m = path.match(/^\/v1\/subscriptions\/(\w+)$/)
    if (m && subs[m[1]] && req.method === "DELETE") {
      if (failDeletes > 0) { failDeletes--; return send(500, { error: { message: "outage" } }) }
      subs[m[1]].status = "canceled"
      return send(200, subs[m[1]])
    }
    if (m && subs[m[1]] && req.method === "POST" && form.cancel_at_period_end) {
      subs[m[1]].cancel_at_period_end = form.cancel_at_period_end === "true"
      return send(200, subs[m[1]])
    }
    m = path.match(/^\/v1\/subscriptions\/(\w+)$/)
    if (m && subs[m[1]]) {
      if (req.method === "POST" && form.trial_end === "now") subs[m[1]].status = "active"
      return send(200, subs[m[1]])
    }
    send(404, { error: { message: "No such object: internal-detail-xyz" } })
  })
})
await new Promise(r => stripeServer.listen(STRIPE_PORT, "127.0.0.1", r))

// ---- The local Worker ----
const kp = await crypto.subtle.generateKey({ name: "Ed25519" }, true, ["sign", "verify"])
const priv = Buffer.from(await crypto.subtle.exportKey("pkcs8", kp.privateKey)).toString("base64")
const dir = mkdtempSync(join(tmpdir(), "mosaik-lic-"))
const origin = `http://127.0.0.1:${PORT}`
let log = ""
const conf = join(dir, "main.toml")
writeFileSync(conf, `name = "mosaik-license-lic"
main = ${JSON.stringify(workerMain)}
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
[[migrations]]
tag = "link-relay-v1"
new_sqlite_classes = ["LinkRelay"]
[[migrations]]
tag = "referrals-v1"
new_sqlite_classes = ["Referrals"]
[[durable_objects.bindings]]
name = "SEATS_DO"
class_name = "LicenceSeats"
[[migrations]]
tag = "licence-seats-v1"
new_sqlite_classes = ["LicenceSeats"]
[[kv_namespaces]]
binding = "LICENSES"
id = "test"
[vars]
ORIGIN = "${origin}"
TEST_MODE = "1"
STRIPE_API = "http://127.0.0.1:${STRIPE_PORT}"
STRIPE_SECRET = "sk_test_standin"
STRIPE_WEBHOOK = "${WEBHOOK_SECRET}"
SIGNING_KEY = "${priv}"
ADMIN_KEY = "admin-test"
PRICES = '{"premium_monthly": "price_m", "premium_lifetime": "price_l"}'
REGIONAL_PRICES = '{"c": {"premium_monthly": "price_mc"}, "bad": {"premium_monthly": "price_x"}}'
TRIAL_CODES = '{"BETA": {"days": 7, "tier": "premium", "max": 100}}'
TRIALS = '{"premium_monthly": 7}'
PROMO = '{"coupon": "XMAS", "plans": ["premium_monthly", "premium_yearly"], "from": "2000-01-01", "until": "2099-12-31", "name": "christmas", "title": {"en": "Holiday deal", "fr": " Offre des fêtes ", "FR": "ignored", "de": ""}}'
REPORTS_PER_IP = "3"
TRIALS_PER_IP = "2"
NEW_PHONES_PER_IP = "3"
REF_MONTH_MAX = "1"
SESSION_LOOKUPS_PER_IP = "8"
LEGAL_NAME = "Test Publisher"
LEGAL_ADDRESS = "Test Street 1, 1000 Town"
LEGAL_EMAIL = "publisher@example.org"
LEGAL_PER_IP = "2"
STRIPE_PRICE_MCP_PRO_MONTHLY = "price_mcp_pm"
STRIPE_PRICE_MCP_PRO_YEARLY = "price_mcp_py"
STRIPE_PRICE_MCP_AGENT_MONTHLY = "price_mcp_am"
STRIPE_PRICE_MCP_AGENT_YEARLY = "price_mcp_ay"
MCP_PROMO = '{"coupon": "MCPAGENT50X3", "plans": ["mcp_agent_monthly", "mcp_agent_yearly", "mcp_pro_monthly", "premium_monthly"], "from": "2026-12-18", "until": "2027-01-31", "name": "launch", "title": {"en": "Launch offer", "fr": "Offre de lancement"}}'
`)
const w = spawn("npx", ["--yes", "wrangler@4", "dev", "-c", conf, "--ip", "127.0.0.1", "--port", String(PORT),
  "--persist-to", join(dir, "state"), "--show-interactive-dev-session=false", "--log-level", "log"], { stdio: ["ignore", "pipe", "pipe"], detached: true })
w.stdout.on("data", d => (log += d))
w.stderr.on("data", d => (log += d))
const stop = () => {
  try { process.kill(-w.pid, "SIGTERM") } catch {}
  stripeServer.close()
  rmSync(dir, { recursive: true, force: true })
}
process.on("exit", stop)
for (let i = 0; ; i++) {
  try { if ((await fetch(`${origin}/terms`)).ok) break } catch {}
  if (i > 120) { console.error(log); throw new Error("wrangler dev did not start") }
  await new Promise(r => setTimeout(r, 500))
}

// ---- Helpers ----
async function call(path, body, now = T0, headers = {}) {
  const r = await fetch(origin + path, { method: "POST", headers: { "content-type": "application/json", "x-test-now": String(now), ...headers }, body: typeof body === "string" ? body : JSON.stringify(body) })
  const text = await r.text()
  let j = {}
  try { j = JSON.parse(text) } catch {}
  return { status: r.status, body: j, text }
}
async function verifyToken(token) {
  const [body, sig] = token.split(".")
  assert.ok(await crypto.subtle.verify({ name: "Ed25519" }, kp.publicKey, Buffer.from(sig, "base64url"), new TextEncoder().encode(body)), "token signature")
  return JSON.parse(Buffer.from(body, "base64url").toString())
}
function webhook(event, t = Math.floor(Date.now() / 1000), secret = WEBHOOK_SECRET) {
  const payload = JSON.stringify(event)
  const sig = createHmac("sha256", secret).update(`${t}.${payload}`).digest("hex")
  return call("/webhook", payload, T0, { "stripe-signature": `t=${t},v1=${sig}` })
}
const putKv = (key, value) => call("/__test/kv", { key, value })
let passed = 0
async function check(name, fn) {
  try { await fn(); passed++; console.log(`ok   ${name}`) } catch (e) { console.log(`FAIL ${name}\n     ${e.message}`); process.exitCode = 1 }
}

// ---- Paid licences ----
await check("a paid session that this Worker didn't open buys nothing", async () => {
  const r = await call("/claim", { session: "cs_test_other", install: hex(16) })
  assert.equal(r.status, 402, r.text)
  const page = await (await fetch(`${origin}/done?session_id=cs_test_other`)).text()
  assert.ok(!/[A-Z2-9]{5}-[A-Z2-9]{5}-[A-Z2-9]{5}-[A-Z2-9]{5}/.test(page), "no key on the page")
})

// These checks come from their own connection: the flood limits of the others stay as they are.
const OWN_IP = { "cf-connecting-ip": "10.9.9.9" }
await check("a full refund revokes the licence and ends its subscription, even after a Stripe outage", async () => {
  const claim = await call("/claim", { session: "cs_test_ref", install: INSTALL_REF }, T0, OWN_IP)
  assert.equal(claim.status, 200, claim.text)
  // A partial refund (a goodwill gesture): nothing changes.
  assert.equal((await webhook({ type: "charge.refunded", data: { object: charges.ch_part } })).status, 200)
  assert.equal((await call("/refresh", { key: claim.body.key, install: INSTALL_REF }, T0, OWN_IP)).status, 200)
  assert.equal(subs.sub_ref.status, "active")
  // The full refund: Stripe fails to end the subscription once, the event is refused (so Stripe
  // sends it again), the licence is already revoked; the second time it ends.
  failDeletes = 1
  const first = await webhook({ type: "charge.refunded", data: { object: charges.ch_ref } })
  assert.equal(first.status, 502, first.text)
  assert.notEqual((await call("/refresh", { key: claim.body.key, install: INSTALL_REF }, T0, OWN_IP)).status, 200, "revoked at once")
  assert.equal(subs.sub_ref.status, "active", "not ended yet")
  assert.equal((await webhook({ type: "charge.refunded", data: { object: charges.ch_ref } })).status, 200)
  assert.equal(subs.sub_ref.status, "canceled")
})

await check("a refund made before the licence was claimed: the licence is born revoked", async () => {
  assert.equal((await webhook({ type: "charge.refunded", data: { object: charges.ch_pre } })).status, 200)
  assert.equal(subs.sub_pre.status, "canceled")
  const claim = await call("/claim", { session: "cs_test_pre", install: INSTALL_PRE }, T0, OWN_IP)
  assert.notEqual(claim.status, 200, "no licence for a payment paid back")
})

await check("an unpaid renewal: a few days of grace from when it was due, not from the next period's end", async () => {
  const claim = await call("/claim", { session: "cs_test_due", install: INSTALL_DUE }, T0, OWN_IP)
  assert.notEqual(claim.status, 200, "10 days unpaid is past the grace: " + claim.text)
})

await check("Stripe's checkout.session.completed makes the licence; claiming it afterwards gives the same one", async () => {
  assert.equal((await webhook({ type: "checkout.session.completed", data: { object: { id: "cs_test_hook" } } })).status, 200)
  // Not one of ours, or not paid: nothing happens, and Stripe isn't asked to send it again.
  assert.equal((await webhook({ type: "checkout.session.completed", data: { object: { id: "cs_test_other" } } })).status, 200)
  const claim = await call("/claim", { session: "cs_test_hook", install: INSTALL_HOOK }, T0, OWN_IP)
  assert.equal(claim.status, 200, claim.text)
})

await check("a chargeback suspends the licence and stops renewals; won, the licence comes back", async () => {
  const claim = await call("/claim", { session: "cs_test_dis", install: INSTALL_DIS }, T0, OWN_IP)
  assert.equal(claim.status, 200, claim.text)
  assert.equal((await webhook({ type: "charge.dispute.created", data: { object: { id: "dp_1", charge: "ch_dis", status: "needs_response" } } })).status, 200)
  assert.notEqual((await call("/refresh", { key: claim.body.key, install: INSTALL_DIS }, T0, OWN_IP)).status, 200)
  assert.equal(subs.sub_dis.cancel_at_period_end, true)
  assert.equal(subs.sub_dis.status, "active", "not ended while it is open")
  assert.equal((await webhook({ type: "charge.dispute.closed", data: { object: { id: "dp_1", charge: "ch_dis", status: "won" } } })).status, 200)
  assert.equal((await call("/refresh", { key: claim.body.key, install: INSTALL_DIS }, T0, OWN_IP)).status, 200, "back after a won dispute")
  assert.equal(subs.sub_dis.cancel_at_period_end, false, "the renewal the dispute stopped goes on again")
})

await check("a mosaik-mcp payment's /done page shows no key (the install claims it itself)", async () => {
  const page = await (await fetch(`${origin}/done?session_id=cs_test_mcpdone`, { headers: OWN_IP })).text()
  assert.ok(!/[A-Z2-9]{5}-[A-Z2-9]{5}-[A-Z2-9]{5}-[A-Z2-9]{5}/.test(page), "no key on the page")
  assert.match(page, /mosaik-mcp account/)
  const claim = await call("/claim", { session: "cs_test_mcpdone", install: INSTALL_DONE }, T0, OWN_IP)
  assert.equal(claim.status, 200, claim.text)
  assert.ok(!page.includes(claim.body.key))
})

await check("the /done page and the app's claim, at the same time, make one licence", async () => {
  const [claim, page] = await Promise.all([
    call("/claim", { session: "cs_test_life", install: INSTALL_LIFE }),
    fetch(`${origin}/done?session_id=cs_test_life`).then(async r => ({ headers: r.headers, html: await r.text() })),
  ])
  assert.equal(claim.status, 200, claim.text)
  assert.equal((await verifyToken(claim.body.token)).p, "premium_lifetime")
  assert.ok(page.html.includes(claim.body.key), "the page shows the same key")
  assert.equal(page.headers.get("cache-control"), "no-store")
  assert.equal(page.headers.get("referrer-policy"), "no-referrer")
  const again = await call("/claim", { session: "cs_test_life", install: INSTALL_LIFE })
  assert.equal(again.body.key, claim.body.key)
  assert.equal((await call("/claim", { session: "cs_test_life", install: hex(16) })).status, 403, "another phone")
})

await check("a card's first trial runs, even when two requests cross; a second trial on it is charged", async () => {
  const [a, b] = await Promise.all([
    call("/claim", { session: "cs_test_t1", install: INSTALL_T1 }),
    call("/claim", { session: "cs_test_t1", install: INSTALL_T1 }),
  ])
  assert.equal(a.status, 200, a.text)
  assert.equal(a.body.key, b.body.key)
  assert.equal(stripeCalls.filter(c => c.method === "POST" && c.path === "/v1/subscriptions/sub_t1").length, 0, "the first trial was not ended")
  const c = await call("/claim", { session: "cs_test_t2", install: INSTALL_T2 })
  assert.equal(c.status, 200, c.text)
  const ended = stripeCalls.filter(x => x.method === "POST" && x.path === "/v1/subscriptions/sub_t2")
  assert.equal(ended.length, 1)
  assert.equal(ended[0].body.trial_end, "now")
})

await check("the plans: install ID in a POST's body, or in a GET's address (older apps)", async () => {
  const install = hex(16)
  const posted = await call("/plans", { install })
  assert.equal(posted.status, 200, posted.text)
  assert.deepEqual(posted.body.plans.map(p => [p.id, p.trialDays]), [["premium_monthly", 7]])
  const got = await (await fetch(`${origin}/plans?install=${install}`)).json()
  assert.deepEqual(got.plans.map(p => [p.id, p.trialDays]), [["premium_monthly", 7]])
  // No install (or not one): the plans, without the trial.
  const none = await call("/plans", {})
  assert.deepEqual(none.body.plans.map(p => [p.id, p.trialDays]), [["premium_monthly", 0]])
  assert.equal((await call("/plans", "not json")).status, 400)
})

await check("no lifetime plan is sold: subscriptions only in /plans and /checkout", async () => {
  const plans = await (await fetch(`${origin}/plans`)).json()
  assert.deepEqual(plans.plans.map(p => p.id), ["premium_monthly"])
  const life = await call("/checkout", { plan: "premium_lifetime", install: hex(16) })
  assert.equal(life.status, 400, life.text)
  assert.ok(!stripeCalls.some(c => c.path === "/v1/checkout/sessions"), "Stripe was not asked")
  const monthly = await call("/checkout", { plan: "premium_monthly", install: hex(16) })
  assert.equal(monthly.status, 200, monthly.text)
  const opened = stripeCalls.filter(c => c.path === "/v1/checkout/sessions")
  assert.equal(opened.length, 1)
  assert.equal(opened[0].body.mode, "subscription")
  assert.equal(opened[0].body["line_items[0][price]"], "price_m")
})

await check("the first month's offer: shown in /plans, applied at checkout, monthly plans only", async () => {
  const plans = await (await fetch(`${origin}/plans`, { headers: { "x-test-country": "FR" } })).json()
  assert.deepEqual(plans.plans[0].promo, {
    name: "christmas", percent: 50, firstAmount: 250, until: Date.parse("2100-01-01T00:00:00Z") / 1000, months: 3,
    title: { en: "Holiday deal", fr: "Offre des fêtes" },
  })
  const before = stripeCalls.length
  const r = await call("/checkout", { plan: "premium_monthly", install: hex(16) }, T0, { "x-test-country": "FR" })
  assert.equal(r.status, 200, r.text)
  const form = stripeCalls.slice(before).find(c => c.path === "/v1/checkout/sessions").body
  assert.equal(form["discounts[0][coupon]"], "XMAS")
  assert.equal(form["metadata[promo]"], "christmas")
  // Stripe refuses a coupon with promotion codes allowed.
  assert.equal(form.allow_promotion_codes, undefined)
})

await check("prices in the visitor's money: francs in Switzerland, euros in the euro area, dollars elsewhere", async () => {
  const seen = {}
  for (const country of ["CH", "FR", "DE", "US", "JP", "GB"]) {
    const plans = await (await fetch(`${origin}/plans`, { headers: { "x-test-country": country } })).json()
    const p = plans.plans[0]
    seen[country] = [p.currency, p.amount, p.promo?.firstAmount]
    assert.equal(p.amounts, undefined, "the other moneys stay on the server")
  }
  assert.deepEqual(seen, {
    CH: ["chf", 590, 295], FR: ["eur", 499, 250], DE: ["eur", 499, 250],
    US: ["usd", 599, 300], JP: ["usd", 599, 300], GB: ["usd", 599, 300],
  })
  // Stripe is told the money only when it isn't the price's own.
  for (const [country, cur] of [["US", "usd"], ["CH", "chf"], ["FR", undefined]]) {
    const before = stripeCalls.length
    const r = await call("/checkout", { plan: "premium_monthly", install: hex(16) }, T0, { "x-test-country": country })
    assert.equal(r.status, 200, r.text)
    assert.equal(stripeCalls.slice(before).find(c => c.path === "/v1/checkout/sessions").body.currency, cur, country)
  }
})

await check("prices by country: group c's price in Nigeria and India, PRICES elsewhere and in groups without prices", async () => {
  const seen = {}
  for (const country of ["NG", "IN", "BR", "FR", "US"]) {
    const plans = await (await fetch(`${origin}/plans`, { headers: { "x-test-country": country } })).json()
    seen[country] = [plans.plans[0].currency, plans.plans[0].amount]
  }
  // Brazil is in group b, which has no prices here: the usual one.
  assert.deepEqual(seen, { NG: ["usd", 209], IN: ["usd", 209], BR: ["usd", 599], FR: ["eur", 499], US: ["usd", 599] })
  for (const [country, price, region] of [["NG", "price_mc", "c"], ["FR", "price_m", undefined]]) {
    const before = stripeCalls.length
    const r = await call("/checkout", { plan: "premium_monthly", install: hex(16) }, T0, { "x-test-country": country })
    assert.equal(r.status, 200, r.text)
    const form = stripeCalls.slice(before).find(c => c.path === "/v1/checkout/sessions").body
    assert.equal(form["line_items[0][price]"], price, country)
    assert.equal(form["metadata[region]"], region, country)
    assert.equal(form.currency, undefined, "group c's price has only its own money")
  }
})

await check("a licence bought at group c's price: its plan, and the subscription page with group c's prices only", async () => {
  const claim = await call("/claim", { session: "cs_test_ng", install: INSTALL_NG })
  assert.equal(claim.status, 200, claim.text)
  assert.equal((await verifyToken(claim.body.token)).p, "premium_monthly")
  // Renewals and changes still find the plan of group c's price.
  const ev = await webhook({ type: "customer.subscription.updated", data: { object: { id: "sub_ng" } } })
  assert.equal(ev.status, 200, ev.text)
  const again = await call("/refresh", { key: claim.body.key, install: INSTALL_NG })
  assert.equal((await verifyToken(again.body.token)).p, "premium_monthly")
  // Opened from France (a VPN, a trip): still group c's prices in the portal.
  const before = stripeCalls.length
  const r = await call("/portal", { key: claim.body.key, install: INSTALL_NG, plan: "premium_monthly" }, T0, { "x-test-country": "FR" })
  assert.equal(r.status, 200, r.text)
  const calls = stripeCalls.slice(before)
  const conf = calls.find(c => c.path === "/v1/billing_portal/configurations")?.body || {}
  const listed = Object.entries(conf).filter(([k]) => /\[prices\]/.test(k)).map(([, v]) => v)
  assert.deepEqual(listed, ["price_mc"])
  assert.equal(calls.find(c => c.path === "/v1/billing_portal/sessions").body["flow_data[subscription_update_confirm][items][0][price]"], "price_mc")
})

await check("a lifetime licence sold before keeps working: claimed again, renewed, on a new phone", async () => {
  const claim = await call("/claim", { session: "cs_test_life", install: INSTALL_LIFE })
  assert.equal(claim.status, 200, claim.text)
  const refresh = await call("/refresh", { key: claim.body.key, install: INSTALL_LIFE }, T0 + 400 * DAY)
  assert.equal(refresh.status, 200, refresh.text)
  assert.equal((await verifyToken(refresh.body.token)).p, "premium_lifetime")
  const other = await call("/activate", { key: claim.body.key, install: hex(16) })
  assert.equal(other.status, 200, other.text)
  assert.equal(other.body.plan, "premium_lifetime")
})

await check("Stripe's own error messages don't reach the caller", async () => {
  const r = await call("/claim", { session: "cs_test_missing", install: hex(16) })
  assert.equal(r.status, 502)
  assert.ok(!r.text.includes("internal-detail"), r.text)
})

await check("a licence takes 6 new phones in 30 days, not a crowd", async () => {
  const key = "CROWD-AAAAA-BBBBB-CCCCC"
  await putKv(`lic:${key}`, { plan: "premium_lifetime", status: "active", subscription: null, devices: [], created: T0 })
  for (let i = 0; i < 6; i++) assert.equal((await call("/activate", { key, install: hex(16) })).status, 200, `phone ${i + 1}`)
  const r = await call("/activate", { key, install: hex(16) })
  assert.equal(r.status, 429, r.text)
})

await check("a key posted online: phones activating at the same moment still get 6 seats, 3 kept", async () => {
  const key = "RUSHH-AAAAA-BBBBB-CCCCC"
  await putKv(`lic:${key}`, { plan: "premium_lifetime", status: "active", subscription: null, devices: [], created: T0 })
  const installs = Array.from({ length: 14 }, () => hex(16))
  const rs = await Promise.all(installs.map(install => call("/activate", { key, install })))
  assert.equal(rs.filter(r => r.status === 200).length, 6, rs.map(r => r.status).join(","))
  // MAX_DEVICES (3): only the 3 phones that joined last can renew.
  const renewed = await Promise.all(installs.map(install => call("/refresh", { key, install })))
  assert.equal(renewed.filter(r => r.status === 200).length, 3, renewed.map(r => r.status).join(","))
})

await check("seats kept in KV by the older server carry over", async () => {
  const key = "OLDKV-AAAAA-BBBBB-CCCCC"
  const install = hex(16)
  const dev = (await call("/__test/hash", { install })).body.hash
  await putKv(`lic:${key}`, { plan: "premium_lifetime", status: "active", subscription: null, devices: [{ id: dev, seen: T0 }], joins: [T0, T0, T0, T0, T0], created: T0 })
  assert.equal((await call("/refresh", { key, install })).status, 200)
  assert.equal((await call("/activate", { key, install: hex(16) })).status, 200)
  assert.equal((await call("/activate", { key, install: hex(16) })).status, 429)
})

// ---- mosaik-mcp's plans ----
await check("mosaik-mcp's plans: their own 4 prices, listed to mosaik-mcp only, with 7 days free", async () => {
  const D = T0 + 101 * DAY
  const install = hex(16)
  const mcp = await call("/plans", { install, product: "mcp" }, D)
  assert.equal(mcp.status, 200, mcp.text)
  assert.deepEqual(mcp.body.plans.map(p => [p.id, p.tier, p.period, p.amount, p.trialDays]), [
    ["mcp_pro_monthly", "pro", "monthly", 1200, 7], ["mcp_pro_yearly", "pro", "yearly", 12000, 7],
    ["mcp_agent_monthly", "agent", "monthly", 2500, 7], ["mcp_agent_yearly", "agent", "yearly", 24000, 7],
  ])
  // The app's list never shows them, and the app's plans never show in mosaik-mcp's.
  const app = await call("/plans", { install }, D)
  assert.ok(!app.body.plans.some(p => p.id.startsWith("mcp_")), app.text)
  assert.ok(!mcp.body.plans.some(p => !p.id.startsWith("mcp_")))
})

await check("an MCP checkout: its price, 7 days free (trial_period_days = 7), the card asked", async () => {
  const D = T0 + 102 * DAY
  for (const [plan, price] of [["mcp_pro_monthly", "price_mcp_pm"], ["mcp_pro_yearly", "price_mcp_py"], ["mcp_agent_monthly", "price_mcp_am"], ["mcp_agent_yearly", "price_mcp_ay"]]) {
    const before = stripeCalls.length
    const r = await call("/checkout", { plan, install: hex(16) })
    assert.equal(r.status, 200, r.text)
    assert.match(r.body.url, /^https:\/\/checkout\.stripe\.test\//)
    const form = stripeCalls.slice(before).find(c => c.path === "/v1/checkout/sessions").body
    assert.equal(form["line_items[0][price]"], price, plan)
    assert.equal(form["subscription_data[trial_period_days]"], "7", plan)
    assert.equal(form.payment_method_collection, "always")
    assert.equal(form["metadata[plan]"], plan)
    assert.equal(form["metadata[region]"], undefined, "one price everywhere")
  }
  assert.equal((await call("/checkout", { plan: "mcp_team_monthly", install: hex(16) })).status, 400)
})

await check("an MCP plan in its trial: the token says app_tier premium and mcp_tier pro (trialing accepted)", async () => {
  const D = T0 + 103 * DAY
  sessions.cs_test_mcp1.metadata.trial_device = (await call("/__test/hash", { install: INSTALL_MCP1 })).body.hash
  const r = await call("/claim", { session: "cs_test_mcp1", install: INSTALL_MCP1 }, D)
  assert.equal(r.status, 200, r.text)
  const t = await verifyToken(r.body.token)
  assert.deepEqual([t.p, t.a, t.m], ["mcp_pro_monthly", "premium", "pro"])
  assert.deepEqual([r.body.app_tier, r.body.mcp_tier], ["premium", "pro"])
  assert.equal(stripeCalls.filter(c => c.method === "POST" && c.path === "/v1/subscriptions/sub_mcp1").length, 0, "the first trial runs")
  // The same install doesn't get the trial again.
  const plans = await call("/plans", { install: INSTALL_MCP1, product: "mcp" }, D)
  assert.ok(plans.body.plans.every(p => p.trialDays === 0), plans.text)
  const before = stripeCalls.length
  assert.equal((await call("/checkout", { plan: "mcp_agent_monthly", install: INSTALL_MCP1 }, D)).status, 200)
  assert.equal(stripeCalls.slice(before).find(c => c.path === "/v1/checkout/sessions").body["subscription_data[trial_period_days]"], undefined)
})

await check("a customer who already had mosaik-mcp's trial (same card): stopped before any charge, and the next page has no trial", async () => {
  const D = T0 + 104 * DAY
  const r = await call("/claim", { session: "cs_test_mcp2", install: INSTALL_MCP2 }, D)
  assert.equal(r.status, 409, r.text)
  assert.match(r.body.error, /already had .*free trial.*anything was charged/)
  assert.equal(stripeCalls.filter(x => x.method === "POST" && x.path === "/v1/subscriptions/sub_mcp2").length, 0, "never charged at once")
  assert.equal(subs.sub_mcp2.status, "canceled")
  // Asked again: the same answer, Stripe not asked again.
  const n = stripeCalls.length
  assert.equal((await call("/claim", { session: "cs_test_mcp2", install: INSTALL_MCP2 }, D)).status, 409)
  assert.equal(stripeCalls.length, n)
  // The next payment page of this install: no trial (the price is what Stripe's page shows).
  const before = stripeCalls.length
  assert.equal((await call("/checkout", { plan: "mcp_agent_monthly", install: INSTALL_MCP2 }, D)).status, 200)
  assert.equal(stripeCalls.slice(before).find(c => c.path === "/v1/checkout/sessions").body["subscription_data[trial_period_days]"], undefined)
})

await check("another card with the same email (any case, spaces): stopped before any charge too", async () => {
  const D = T0 + 104 * DAY + 3600_000
  const r = await call("/claim", { session: "cs_test_mcp4", install: INSTALL_MCP4 }, D)
  assert.equal(r.status, 409, r.text)
  assert.equal(subs.sub_mcp4.status, "canceled")
})

await check("the app's plans give no MCP right: mcp_tier free, app_tier as bought", async () => {
  const D = T0 + 105 * DAY
  const r = await call("/claim", { session: "cs_test_life", install: INSTALL_LIFE }, D)
  const t = await verifyToken(r.body.token)
  assert.deepEqual([t.a, t.m], ["premium", "free"])
  const key = "PLUSS-AAAAA-BBBBB-CCCCC"
  await putKv(`lic:${key}`, { plan: "plus_monthly", status: "active", subscription: null, periodEnd: end, devices: [], created: T0 })
  const p = await call("/activate", { key, install: hex(16) })
  assert.equal(p.status, 200, p.text)
  const tp = await verifyToken(p.body.token)
  assert.deepEqual([tp.a, tp.m], ["plus", "free"])
})

await check("the 4 MCP prices map to their plans: a change to MCP Agent yearly on Stripe's page reaches the token", async () => {
  const D = T0 + 106 * DAY
  const r = await call("/claim", { session: "cs_test_mcp3", install: INSTALL_MCP3 }, D)
  assert.equal(r.status, 200, r.text)
  assert.equal((await verifyToken(r.body.token)).m, "pro")
  subs.sub_mcp3.items.data[0].price.id = "price_mcp_ay"
  assert.equal((await webhook({ type: "customer.subscription.updated", data: { object: { id: "sub_mcp3" } } })).status, 200)
  const t = await verifyToken((await call("/refresh", { key: r.body.key, install: INSTALL_MCP3 }, D)).body.token)
  assert.deepEqual([t.p, t.a, t.m], ["mcp_agent_yearly", "premium", "agent"])
  // The subscription page offers mosaik-mcp's prices only.
  const before = stripeCalls.length
  assert.equal((await call("/portal", { key: r.body.key, install: INSTALL_MCP3, plan: "mcp_pro_monthly" }, D)).status, 200)
  const conf = stripeCalls.slice(before).find(c => c.path === "/v1/billing_portal/configurations")?.body || {}
  const listed = Object.entries(conf).filter(([k]) => /\[prices\]/.test(k)).map(([, v]) => v).sort()
  assert.deepEqual(listed, ["price_mcp_am", "price_mcp_ay", "price_mcp_pm", "price_mcp_py"])
})

await check("an MCP subscription cancelled or expired: the licence stops renewing (back to Free), nothing else breaks", async () => {
  const D = T0 + 107 * DAY
  const claim = await call("/claim", { session: "cs_test_mcp3", install: INSTALL_MCP3 }, D)
  subs.sub_mcp3.status = "canceled"
  assert.equal((await webhook({ type: "customer.subscription.deleted", data: { object: { id: "sub_mcp3" } } })).status, 200)
  const r = await call("/refresh", { key: claim.body.key, install: INSTALL_MCP3 }, D)
  assert.equal(r.status, 402, r.text)
})

await check("a payment page not paid yet, then given up: pending, closed by its install only, then expired", async () => {
  const D = T0 + 108 * DAY
  assert.equal((await call("/claim", { session: "cs_test_open", install: INSTALL_EXP }, D)).status, 402)
  const opened = await call("/checkout", { plan: "mcp_pro_monthly", install: INSTALL_EXP }, D)
  assert.equal(opened.status, 200, opened.text)
  const session = opened.body.session
  assert.equal((await call("/checkout/expire", { session, install: hex(16) })).status, 404, "another install")
  const r = await call("/checkout/expire", { session, install: INSTALL_EXP }, D)
  assert.equal(r.status, 200, r.text)
  assert.ok(stripeCalls.some(c => c.method === "POST" && c.path === `/v1/checkout/sessions/${session}/expire`))
  const after = await call("/claim", { session, install: INSTALL_EXP }, D)
  assert.equal(after.status, 410, after.text)
  assert.equal((await call("/claim", { session: "cs_test_expired", install: INSTALL_EXP }, D)).status, 410)
})

// ---- Webhooks ----
await check("webhooks: a bad or old signature is refused", async () => {
  const ev = { id: "evt_1", type: "customer.subscription.updated", data: { object: { id: "sub_w", status: "active" } } }
  assert.equal((await webhook(ev, undefined, "another-secret")).status, 400)
  assert.equal((await webhook(ev, Math.floor(Date.now() / 1000) - 3600)).status, 400)
  assert.equal((await webhook(ev)).status, 200)
})

await check("webhooks: an old event arriving late doesn't bring a cancelled licence back", async () => {
  const key = "WEBHK-AAAAA-BBBBB-CCCCC"
  const install = hex(16)
  await putKv(`lic:${key}`, { plan: "premium_monthly", status: "active", subscription: "sub_w", periodEnd: end, devices: [], created: T0 })
  await putKv(`sub:sub_w`, key)
  assert.equal((await call("/activate", { key, install })).status, 200)
  subs.sub_w.status = "canceled"
  // The "updated" event of before the cancellation, delivered after it.
  const r = await webhook({ id: "evt_2", type: "customer.subscription.updated", data: { object: { id: "sub_w", status: "active", current_period_end: end } } })
  assert.equal(r.status, 200, r.text)
  assert.equal((await call("/refresh", { key, install })).status, 402)
})

// ---- Requests ----
await check("an oversized or non-object body is refused before parsing", async () => {
  assert.equal((await call("/report", { text: "x".repeat(3 * 1024 * 1024), install: "a".repeat(22) })).status, 413)
  assert.equal((await call("/claim", "x".repeat(100 * 1024))).status, 413)
  assert.equal((await call("/claim", "null")).status, 400)
})

await check("the web page's counts: a visit or a download, as plain text, anything else refused", async () => {
  const send = b => fetch(`${origin}/site`, { method: "POST", headers: { "content-type": "text/plain" }, body: JSON.stringify(b) })
  const r = await send({ e: "visit", src: "reddit", c: "beta41", p: "fr", os: "android", lang: "fr-CH" })
  assert.equal(r.status, 204)
  assert.equal(r.headers.get("access-control-allow-origin"), "*")
  assert.equal((await send({ e: "download" })).status, 204)
  assert.equal((await send({ e: "purchase" })).status, 400)
  assert.equal((await fetch(`${origin}/site`, { method: "POST", body: "x".repeat(4096) })).status, 413)
})

await check("/admin: the key in a header, and only reports can be read one by one", async () => {
  assert.equal((await fetch(`${origin}/admin`, { headers: { "x-admin-key": "admin-test" } })).status, 200)
  assert.equal((await fetch(`${origin}/admin?report=lic:CROWD-AAAAA-BBBBB-CCCCC`, { headers: { "x-admin-key": "admin-test" } })).status, 404)
  assert.equal((await fetch(`${origin}/admin`, { headers: { "x-admin-key": "wrong" } })).status, 403)
})

// ---- Daily limits per connection ----
await check("reports: a few per connection a day, whatever report ID is sent", async () => {
  for (let i = 0; i < 3; i++) assert.equal((await call("/report", { text: "it broke", install: hex(11) })).status, 200)
  assert.equal((await call("/report", { text: "it broke", install: hex(11) })).status, 429)
  assert.equal((await call("/report", { text: "next day", install: hex(11) }, T0 + DAY)).status, 200)
})

await check("trial codes: a few per connection a day, whatever Android ID is sent", async () => {
  for (let i = 0; i < 2; i++) assert.equal((await call("/trial", { code: "BETA", install: hex(16), device: hex(32) })).status, 200)
  assert.equal((await call("/trial", { code: "BETA", install: hex(16), device: hex(32) })).status, 429)
})

await check("a popup's trial only from its start date and in its share", async () => {
  const put = await fetch(`${origin}/admin/popups`, {
    method: "PUT", headers: { "x-admin-key": "admin-test", "content-type": "application/json" },
    body: JSON.stringify([
      { id: "later-gift", title: "Later", action: "trial", trial: { days: 7 }, from: "2099-01-01" },
      { id: "nobody-gift", title: "Nobody", action: "trial", trial: { days: 7 }, share: 0 },
    ]),
  })
  assert.equal(put.status, 200)
  assert.equal((await call("/trial", { code: "POPUP:LATER-GIFT", install: hex(16), device: hex(32) }, T0 + 5 * DAY)).status, 403)
  assert.equal((await call("/trial", { code: "POPUP:NOBODY-GIFT", install: hex(16), device: hex(32) }, T0 + 5 * DAY)).status, 403)
})

await check("welcome: a few new phones per connection a day; known phones still answered", async () => {
  const day = T0 + 20 * DAY
  const first = { install: hex(16), device: hex(32) }
  assert.equal((await call("/welcome", first, day)).status, 200)
  for (let i = 0; i < 2; i++) assert.equal((await call("/welcome", { install: hex(16), device: hex(32) }, day)).status, 200)
  assert.equal((await call("/welcome", { install: hex(16), device: hex(32) }, day)).status, 429)
  assert.equal((await call("/welcome", first, day)).status, 200)
})

await check("REF_MONTH_MAX: a referrer is rewarded for so many friends in 30 days", async () => {
  const day = T0 + 40 * DAY
  const R = { install: hex(16), device: hex(32) }
  const code = (await call("/welcome", R, day)).body.code
  for (const n of [1, 2]) {
    const f = { install: hex(16), device: hex(32) }
    await call("/welcome", { ...f, ref: code }, day)
    for (let d = 0; d < 3; d++) await call("/welcome", { ...f, networks: 1 }, day + d * DAY + n * 3600e3)
  }
  const r = (await call("/welcome", R, day + 3 * DAY)).body
  assert.equal(r.ok, 2)
  assert.equal(r.earned, 5)
  assert.equal(r.capped, 5)
})

await check("made-up session IDs: a few Stripe lookups per connection a day; known ones still answered", async () => {
  let codes = []
  for (let i = 0; i < 10; i++) codes.push((await call("/claim", { session: `cs_test_made_up_${i}`, install: hex(16) }, T0 + 60 * DAY)).status)
  assert.ok(codes.includes(502) && codes.at(-1) === 429, codes.join(","))
  assert.equal((await call("/claim", { session: "cs_test_life", install: INSTALL_LIFE }, T0 + 60 * DAY)).status, 200)
})

await check("legal notice: the page carries no identity, a tap shows it, a few times a day per connection", async () => {
  const page = await fetch(`${origin}/legal`)
  const html = await page.text()
  assert.equal(page.status, 200)
  assert.match(page.headers.get("x-robots-tag") || "", /noindex/)
  for (const v of ["Test Publisher", "Test Street", "publisher@example.org"]) assert.ok(!html.includes(v), v)
  for (const p of ["/terms", "/privacy"]) assert.ok(!(await (await fetch(origin + p)).text()).includes("Test Street"), p)
  const r = await call("/legal", {})
  assert.equal(r.status, 200, r.text)
  assert.deepEqual(r.body, { name: "Test Publisher", address: "Test Street 1, 1000 Town", email: "publisher@example.org" })
  assert.equal((await call("/legal", {})).status, 200)
  assert.equal((await call("/legal", {})).status, 429)
})

await check("pages in the visitor's language: ?lang, else Accept-Language, else English; Stripe too", async () => {
  const get = async (p, lang) => (await fetch(origin + p, { headers: lang ? { "accept-language": lang } : {} })).text()
  assert.match(await get("/cancel", "de-CH,de;q=0.9,en;q=0.8"), /Zahlung abgebrochen/)
  assert.match(await get("/cancel", "ja,it;q=0.5,fr;q=0.7"), /Paiement annulé/)
  assert.match(await get("/cancel?lang=pt", "de"), /Pagamento cancelado/)
  assert.match(await get("/cancel", "ja"), /Payment cancelled/)
  assert.match(await get("/back", "es"), /Vuelve a Mosaik/)
  assert.match(await get("/legal?lang=it"), /Note legali/)
  assert.match(await get("/done?session_id=bad", "it"), /Questo link non è valido/)
  const before = stripeCalls.length
  const r = await call("/checkout", { plan: "premium_monthly", install: hex(16) }, T0, { "accept-language": "pt-BR" })
  assert.equal(r.status, 200, r.text)
  const form = stripeCalls.slice(before).find(c => c.path === "/v1/checkout/sessions").body
  assert.equal(form.locale, "pt-BR")
  assert.match(form.cancel_url, /\/cancel\?lang=pt$/)
  assert.match(form.success_url, /lang=pt$/)
})

await check("a message to the phone that sent a report: shown first among its popups, marked delivered, gone after forget", async () => {
  const install = hex(16)
  const ref = createHash("sha256").update(`mosaik-report:${install}`).digest("base64url").slice(0, 22)
  const later = T0 + 60 * DAY
  assert.equal((await call("/report", { text: "the reply test", install: ref, version: "1.0.0-beta.5 (30)" }, later)).status, 200)
  const admin = (method, body, q = "") => fetch(`${origin}/admin/messages${q}`, { method, headers: { "x-admin-key": "admin-test", "content-type": "application/json" }, body: body && JSON.stringify(body) })
  // The dashboard offers to reply to it.
  const html = await (await fetch(`${origin}/admin?format=html`, { headers: { "x-admin-key": "admin-test" } })).text()
  assert.ok(html.includes(`data-to="${ref}"`), "a Répondre button for the report")
  // Only with the admin key, only text and links to our sites.
  assert.equal((await fetch(`${origin}/admin/messages`, { method: "POST", headers: { "x-admin-key": "wrong" }, body: JSON.stringify({ to: ref, text: "hi" }) })).status, 403)
  assert.equal((await admin("POST", { to: ref, text: "hi", url: "https://evil.example/login" })).status, 400)
  assert.equal((await admin("POST", { to: ref, text: "hi", url: "http://github.com/x" })).status, 400)
  assert.equal((await admin("POST", { to: ref, text: "x".repeat(601) })).status, 400)
  assert.equal((await admin("POST", { to: "short", text: "hi" })).status, 400)
  const sent = await admin("POST", { to: ref, text: "Thanks! Fixed in beta 6.\u0007", url: "https://discord.gg/mosaik" })
  assert.equal(sent.status, 200)
  const id = (await sent.json()).message.id
  const ask = () => call("/popups", { install, lang: "fr", version: 30, tier: "free", days: 0 }, later)
  const first = (await ask()).body.popups[0]
  assert.deepEqual([first.id, first.title, first.text, first.action, first.url, first.button], [`msg-${id}`, "Un message de Mosaik", "Thanks! Fixed in beta 6.", "url", "https://discord.gg/mosaik", "Ouvrir"])
  // Another phone doesn't get it.
  assert.ok(!(await call("/popups", { install: hex(16), lang: "fr", version: 30, tier: "free", days: 0 }, later)).body.popups.some(p => p.id.startsWith("msg-")))
  const listed = await (await admin("GET", null, `?to=${ref}`)).json()
  assert.ok(listed.messages[0].delivered, "marked delivered")
  // Extra Privacy's "forget" deletes the messages with the reports.
  assert.equal((await call("/forget", { install: ref }, later)).status, 200)
  assert.equal((await ask()).body.popups.filter(p => p.id.startsWith("msg-")).length, 0)
})


// ---- mosaik-mcp's launch offer (MCP_PROMO) and "my subscription" ----

const checkoutForm = before => stripeCalls.slice(before).find(c => c.path === "/v1/checkout/sessions")?.body

await check("MCP_PROMO: MCP Agent monthly only, with its 7 days free, without promotion codes; the app's PROMO stays the app's", async () => {
  const at = Date.UTC(2027, 0, 20, 12)
  const plans = await call("/plans", { install: hex(16), product: "mcp" }, at)
  assert.equal(plans.status, 200, plans.text)
  const agent = plans.body.plans.find(p => p.id === "mcp_agent_monthly")
  assert.deepEqual(agent.promo, { name: "launch", percent: 50, firstAmount: 1250, until: Date.parse("2027-02-01T00:00:00Z") / 1000, months: 3, title: { en: "Launch offer", fr: "Offre de lancement" } })
  // Yearly plans and MCP Pro: no offer (monthly only; an app plan in MCP_PROMO is ignored; MCP Pro
  // is named in MCP_PROMO here, but the coupon applies to MCP Agent's product only).
  assert.ok(plans.body.plans.filter(p => p.id !== "mcp_agent_monthly").every(p => !p.promo), plans.text)
  let before = stripeCalls.length
  const r = await call("/checkout", { plan: "mcp_agent_monthly", install: hex(16) }, at)
  assert.equal(r.status, 200, r.text)
  let form = checkoutForm(before)
  assert.equal(form["discounts[0][coupon]"], "MCPAGENT50X3")
  assert.equal(form["metadata[promo]"], "launch")
  assert.equal(form["subscription_data[trial_period_days]"], "7", "the trial and the offer together")
  assert.equal(form.allow_promotion_codes, undefined)
  // MCP Pro: no offer, promotion codes allowed.
  before = stripeCalls.length
  assert.equal((await call("/checkout", { plan: "mcp_pro_monthly", install: hex(16) }, at)).status, 200)
  form = checkoutForm(before)
  assert.equal(form["discounts[0][coupon]"], undefined)
  assert.equal(form.allow_promotion_codes, "true")
  // The app's checkout keeps the app's offer, never mosaik-mcp's.
  before = stripeCalls.length
  assert.equal((await call("/checkout", { plan: "premium_monthly", install: hex(16) }, at, { "x-test-country": "FR" })).status, 200)
  assert.equal(checkoutForm(before)["discounts[0][coupon]"], "XMAS")
  // …and the app's list doesn't show mosaik-mcp's offer.
  assert.ok((await call("/plans", { install: hex(16) }, at)).body.plans.every(p => p.promo?.name !== "launch"))
})

await check("MCP_PROMO before its start or after its end: no offer, no coupon, promotion codes allowed", async () => {
  for (const at of [Date.UTC(2026, 11, 17, 23), Date.UTC(2027, 1, 1, 0, 0, 1)]) {
    const plans = await call("/plans", { install: hex(16), product: "mcp" }, at)
    assert.ok(plans.body.plans.every(p => !p.promo), `${new Date(at).toISOString()}: ${plans.text}`)
    const before = stripeCalls.length
    const r = await call("/checkout", { plan: "mcp_agent_monthly", install: hex(16) }, at)
    assert.equal(r.status, 200, r.text)
    const form = checkoutForm(before)
    assert.equal(form["discounts[0][coupon]"], undefined, new Date(at).toISOString())
    assert.equal(form["metadata[promo]"], undefined)
    assert.equal(form.allow_promotion_codes, "true")
    assert.equal(form["subscription_data[trial_period_days]"], "7")
  }
  // Its last day still counts (UTC days, both included).
  const before = stripeCalls.length
  await call("/checkout", { plan: "mcp_agent_monthly", install: hex(16) }, Date.UTC(2027, 0, 31, 23, 59))
  assert.equal(checkoutForm(before)["discounts[0][coupon]"], "MCPAGENT50X3")
})

await check("my subscription (/account): plan, trial, renewal, cancellation, price, offer, email, devices; only for a device of the licence", async () => {
  const claimed = await call("/claim", { session: "cs_test_acc", install: INSTALL_ACC })
  assert.equal(claimed.status, 200, claimed.text)
  const key = claimed.body.key
  const r = await call("/account", { key, install: INSTALL_ACC })
  assert.equal(r.status, 200, r.text)
  const a = r.body
  assert.deepEqual([a.plan, a.app_tier, a.mcp_tier, a.status, a.active, a.live], ["mcp_agent_monthly", "premium", "agent", "trialing", true, true])
  assert.deepEqual([a.trial_end, a.period_end, a.cancel_at_period_end, a.cancel_at], [endFar - 360 * 86400, endFar, true, endFar])
  assert.deepEqual([a.amount, a.currency, a.interval, a.interval_count], [2500, "eur", "month", 1])
  assert.deepEqual(a.discount, { percent: 50, amount_off: 0, until: endFar - 300 * 86400, name: "MCP Agent launch" })
  assert.equal(a.email, "acc@example.org")
  assert.deepEqual(a.devices, { used: 1, max: 3 })
  assert.equal(a.manage, true)
  assert.ok(!JSON.stringify(a).includes("cus_acc") && !JSON.stringify(a).includes("sub_acc"), "no Stripe IDs")
  // Another computer: refused (it must activate the key first); a key nobody has: unknown.
  assert.equal((await call("/account", { key, install: hex(16) })).status, 403)
  assert.equal((await call("/account", { key: "AAAAA-BBBBB-CCCCC-DDDDD", install: INSTALL_ACC })).status, 404)
  // Stripe down: the licence as kept, said so.
  const saved = subs.sub_acc
  delete subs.sub_acc
  const off = await call("/account", { key, install: INSTALL_ACC })
  subs.sub_acc = saved
  assert.equal(off.status, 200, off.text)
  assert.deepEqual([off.body.live, off.body.plan, off.body.active], [false, "mcp_agent_monthly", true])
})

await check("Stripe's page opened from mosaik-mcp comes back to a page that says to close it, not to the app", async () => {
  const key = (await call("/claim", { session: "cs_test_acc", install: INSTALL_ACC })).body.key
  const before = stripeCalls.length
  const r = await call("/portal", { key, install: INSTALL_ACC, from: "mcp" }, T0, { "accept-language": "fr" })
  assert.equal(r.status, 200, r.text)
  const form = stripeCalls.slice(before).find(c => c.path === "/v1/billing_portal/sessions").body
  assert.equal(form.return_url, `${origin}/back?lang=fr&from=mcp`)
  assert.equal(form.locale, "fr")
  const page = await (await fetch(`${origin}/back?lang=fr&from=mcp`)).text()
  assert.match(page, /fermer cet onglet/)
  assert.doesNotMatch(page, /omnichat:\/\//)
  // From the app: back to the app, as before.
  const b2 = stripeCalls.length
  await call("/portal", { key, install: INSTALL_ACC })
  assert.equal(stripeCalls.slice(b2).find(c => c.path === "/v1/billing_portal/sessions").body.return_url, `${origin}/back?lang=en`)
})

await check("no checkout sent to Stripe ever had both a coupon and promotion codes", async () => {
  const forms = stripeCalls.filter(c => c.method === "POST" && c.path === "/v1/checkout/sessions").map(c => c.body)
  assert.ok(forms.length >= 10, `${forms.length} checkouts`)
  for (const f of forms) {
    assert.ok(!(f.allow_promotion_codes && Object.keys(f).some(k => k.startsWith("discounts["))), JSON.stringify(f))
  }
})

if (process.exitCode) console.log("\n--- wrangler log (end) ---\n" + log.slice(-4000))
console.log(`\n${passed} passed${process.exitCode ? ", some FAILED" : ""}`)
stop()
process.exit(process.exitCode || 0)
