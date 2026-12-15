// Plays the welcome Premium and referral journeys against `wrangler dev` (local, nothing deployed).
//   node server/license/test/referral-flows.mjs
// Starts a stand-in for Stripe's API on 127.0.0.1, a local Worker with a throwaway signing key and
// TEST_MODE=1 (the clock moves through the x-test-now header), then checks each journey.
import { spawn } from "node:child_process"
import { createServer } from "node:http"
import { mkdtempSync, writeFileSync, rmSync } from "node:fs"
import { tmpdir } from "node:os"
import { join, dirname, resolve } from "node:path"
import { fileURLToPath } from "node:url"
import assert from "node:assert/strict"

const here = dirname(fileURLToPath(import.meta.url))
const workerMain = resolve(here, "..", "worker.js")
const DAY = 86400e3
const PORT = 8790 + Math.floor(Math.random() * 100)
const STRIPE_PORT = PORT + 200

// ---- Stripe stand-in: one subscription, sub_test ----
const T0 = Date.UTC(2027, 0, 10, 12) // a fixed noon, so "different days" are plain
const subs = { sub_test: { id: "sub_test", status: "active", current_period_end: T0 / 1000 + 30 * 86400, cancel_at_period_end: false, trial_end: null } }
const stripeCalls = []
const stripeServer = createServer((req, res) => {
  let data = ""
  req.on("data", c => (data += c))
  req.on("end", () => {
    if (req.url === "/turnstile/v0/siteverify") {
      res.writeHead(200, { "content-type": "application/json" })
      return res.end(JSON.stringify({ success: new URLSearchParams(data).get("response") === "a-person" }))
    }
    const m = req.url.match(/^\/v1\/subscriptions\/([\w]+)/)
    const sub = m && subs[m[1]]
    stripeCalls.push({ method: req.method, url: req.url, body: Object.fromEntries(new URLSearchParams(data)) })
    if (!sub) { res.writeHead(404); return res.end(JSON.stringify({ error: { message: "no such" } })) }
    if (req.method === "POST") {
      const f = Object.fromEntries(new URLSearchParams(data))
      if (f.trial_end) { sub.trial_end = Number(f.trial_end); sub.status = "trialing"; sub.current_period_end = sub.trial_end }
    }
    res.writeHead(200, { "content-type": "application/json" })
    res.end(JSON.stringify(sub))
  })
})
await new Promise(r => stripeServer.listen(STRIPE_PORT, "127.0.0.1", r))

// ---- A throwaway signing key and the local config ----
const kp = await crypto.subtle.generateKey({ name: "Ed25519" }, true, ["sign", "verify"])
const priv = Buffer.from(await crypto.subtle.exportKey("pkcs8", kp.privateKey)).toString("base64")
const dir = mkdtempSync(join(tmpdir(), "mosaik-ref-"))
const origin = `http://127.0.0.1:${PORT}`
const procs = []
let log = ""

/** A local Worker on `port`, with extra [vars] lines; resolves once it answers. */
async function startWorker(name, port, extra = "") {
  const conf = join(dir, `${name}.toml`)
  writeFileSync(conf, `name = "mosaik-license-${name}"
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
ORIGIN = "http://127.0.0.1:${port}"
TEST_MODE = "1"
STRIPE_API = "http://127.0.0.1:${STRIPE_PORT}"
STRIPE_SECRET = "sk_test_standin"
SIGNING_KEY = "${priv}"
ADMIN_KEY = "admin-test"
PRICES = "{}"
# Every phone of these journeys comes from 127.0.0.1 (licence-flows.mjs tests the limit itself).
NEW_PHONES_PER_IP = "100000"
# The cap and leaderboard journeys need more than 6 friends a month (licence-flows.mjs tests it).
REF_MONTH_MAX = "0"
${extra}`)
  const w = spawn("npx", ["--yes", "wrangler@4", "dev", "-c", conf, "--ip", "127.0.0.1", "--port", String(port),
    "--persist-to", join(dir, `state-${name}`), "--show-interactive-dev-session=false", "--log-level", "log"], { stdio: ["ignore", "pipe", "pipe"], detached: true })
  w.stdout.on("data", d => (log += d))
  w.stderr.on("data", d => (log += d))
  procs.push(w)
  for (let i = 0; ; i++) {
    try { if ((await fetch(`http://127.0.0.1:${port}/terms`)).ok) return } catch {}
    if (i > 120) { console.error(log); throw new Error("wrangler dev did not start") }
    await new Promise(r => setTimeout(r, 500))
  }
}
const stop = () => {
  for (const w of procs) try { process.kill(-w.pid, "SIGTERM") } catch {}
  stripeServer.close()
  rmSync(dir, { recursive: true, force: true })
}
process.on("exit", stop)
await startWorker("main", PORT, `CHRISTMAS = "on"
CHRISTMAS_START = "2026-12-10T23:00:00Z"
BOARD_PER_IP = "25"
ORIGINS = "http://localhost:${PORT}"
`)

// ---- Helpers ----
const hex = n => Array.from(crypto.getRandomValues(new Uint8Array(n)), b => b.toString(16).padStart(2, "0")).join("")
async function deviceHash(install) {
  const d = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(`omnichat-device:${install}`))
  return Buffer.from(d).toString("base64url").slice(0, 22)
}
async function call(path, body, now = T0, base = origin) {
  const r = await fetch(base + path, { method: "POST", headers: { "content-type": "application/json", "x-test-now": String(now) }, body: JSON.stringify(body) })
  return { status: r.status, body: await r.json() }
}
function phone() { return { install: hex(16), device: hex(32) } }
const welcome = (p, now = T0, extra = {}) => call("/welcome", { ...p, ...extra }, now)
async function verifyToken(token, install, plan = "premium_gift") {
  const [body, sig] = token.split(".")
  const ok = await crypto.subtle.verify({ name: "Ed25519" }, kp.publicKey, Buffer.from(sig, "base64url"), new TextEncoder().encode(body))
  assert.ok(ok, "token signature")
  const c = JSON.parse(Buffer.from(body, "base64url").toString())
  assert.equal(c.p, plan)
  assert.equal(c.d, await deviceHash(install))
  return c
}
/** Runs a friend through 3 days of use with a network, from `start`. */
async function useThreeDays(p, start, networks = 1) {
  let r
  for (let d = 0; d < 3; d++) r = await welcome(p, start + d * DAY, { networks })
  return r
}
let passed = 0
async function check(name, fn) {
  try { await fn(); passed++; console.log(`ok   ${name}`) } catch (e) { console.log(`FAIL ${name}\n     ${e.message}`); process.exitCode = 1 }
}

// ---- Journeys ----
await check("Christmas reaches expired installs and protects offline phones without renewing spent days", async () => {
  const end = Date.parse("2026-12-24T23:00:00Z")
  const start = end - 14 * DAY
  const spent = phone(), offline = phone()
  await welcome(spent, start - 4 * DAY)
  await welcome(offline, start - DAY / 2)
  const r = await welcome(spent, start, { christmasPrivacy: true })
  assert.equal((await verifyToken(r.body.token, spent.install, "privacy_christmas")).e, end / 1000)
  assert.equal((await welcome(spent, end)).body.token, undefined)
  assert.equal((await welcome(offline, end + DAY)).body.until, end + 2.5 * DAY)
})

await check("Christmas preserves welcome and referral days and shares the exact signed deadline", async () => {
  const end = Date.parse("2026-12-24T23:00:00Z")
  const start = end - 14 * DAY
  const old = phone(), payer = phone(), friend = phone(), desktop = phone()
  const modern = { christmasPrivacy: true }
  const key = "PAYER-XXXXX-YYYYY-ZZZZZ"
  await call("/__test/kv", { key: `lic:${key}`, value: { plan: "privacy_monthly", subscription: "sub_test", status: "active", periodEnd: T0 / 1000, devices: [{ id: await deviceHash(payer.install), seen: start }] } })
  await welcome(old, start - DAY)
  const legacy = await welcome(old, start)
  assert.equal((await verifyToken(legacy.body.token, old.install)).e, end / 1000)
  const code = legacy.body.code
  for (const p of [old, friend, { ...payer, key }]) {
    const r = await welcome(p, start + DAY, modern)
    assert.equal((await verifyToken(r.body.token, p.install, "privacy_christmas")).e, end / 1000)
  }
  const invite = await call("/invite", { ...friend, ...modern, code }, start + DAY)
  await verifyToken(invite.body.token, friend.install, "privacy_christmas")
  await useThreeDays(friend, start + DAY)
  const shared = await call("/welcome/share", { ...old, ...modern, to: desktop.install }, end - 1)
  assert.equal((await verifyToken(shared.body.token, desktop.install, "privacy_christmas")).e, end / 1000)
  for (const [p, days] of [[old, 7], [friend, 10], [payer, 3]]) {
    const last = await welcome(p, end - 1, modern)
    await verifyToken(last.body.token, p.install, "privacy_christmas")
    const r = await welcome(p, end, modern)
    assert.equal(r.body.stockDays, days)
    assert.equal((await verifyToken(r.body.token, p.install)).e, (end + days * DAY) / 1000)
  }
})

const A = phone()
let codeA
await check("a new phone gets 3 days of Premium, with a signed token", async () => {
  const r = await welcome(A)
  assert.equal(r.status, 200, JSON.stringify(r.body))
  assert.match(r.body.code, /^[A-Z2-9]{8}$/)
  assert.equal(r.body.link, `${origin}/r/${r.body.code}`)
  assert.equal(r.body.until, T0 + 3 * DAY)
  const c = await verifyToken(r.body.token, A.install)
  assert.equal(c.e, Math.floor((T0 + 3 * DAY) / 1000))
  codeA = r.body.code
})

await check("the welcome is once per phone, even after a reinstall", async () => {
  const again = await welcome({ ...A, install: hex(16) }, T0 + 5 * DAY)
  assert.equal(again.body.code, codeA)
  assert.equal(again.body.until, T0 + 3 * DAY)
  assert.equal(again.body.token, undefined, "no token once the welcome days are over")
})

await check("the welcome is once per install too: made-up Android IDs with a real install get nothing new", async () => {
  for (let i = 0; i < 3; i++) {
    const r = await welcome({ install: A.install, device: hex(32) }, T0 + DAY + i * 3600e3)
    assert.equal(r.status, 200, JSON.stringify(r.body))
    assert.equal(r.body.code, codeA)
    assert.equal(r.body.until, T0 + 3 * DAY)
  }
})

const B = phone()
await check("reached by its other name (ORIGINS), the server makes its links with that name", async () => {
  const other = `http://localhost:${PORT}`
  const r = await call("/welcome", phone(), T0, other)
  assert.equal(r.status, 200, JSON.stringify(r.body))
  assert.equal(r.body.link, `${other}/r/${r.body.code}`)
})

await check("a friend invited through the link counts as pending", async () => {
  const r = await welcome(B, T0, { ref: codeA.toLowerCase().replace(/(....)/, "$1-") })
  assert.equal(r.body.invited, true)
  assert.equal(r.body.validated, false)
  const a = await welcome(A, T0)
  assert.equal(a.body.pending, 1)
  assert.equal(a.body.ok, 0)
})

await check("a phone cannot use its own code, nor a second code, nor a made-up one", async () => {
  const C = phone()
  const c = await welcome(C)
  assert.equal((await call("/invite", { ...C, code: c.body.code })).status, 409)
  assert.equal((await call("/invite", { ...C, code: "ZZZZ9999" })).status, 404)
  assert.equal((await call("/invite", { ...B, code: c.body.code })).status, 409)
})

await check("two phones cannot invite each other", async () => {
  const r = await welcome(B)
  const back = await call("/invite", { ...A, code: r.body.code })
  assert.equal(back.status, 409)
  assert.match(back.body.error, /invited by you/)
})

await check("a code can be entered during the first week only", async () => {
  const D = phone()
  await welcome(D)
  assert.equal((await call("/invite", { ...D, code: codeA }, T0 + 8 * DAY)).status, 410)
})

await check("not validated without 3 different days, nor without a network", async () => {
  await welcome(B, T0 + 1 * DAY, { networks: 1 })
  let r = await welcome(B, T0 + 1 * DAY + 3600e3, { networks: 1 }) // same day again
  assert.equal(r.body.daysUsed, 2)
  r = await welcome(B, T0 + 2 * DAY, { networks: 0 })
  assert.equal(r.body.daysUsed, 3)
  assert.equal(r.body.validated, false)
})

await check("validated: the friend gets 7 more days, the referrer 5", async () => {
  const r = await welcome(B, T0 + 2 * DAY + 60e3, { networks: 2 })
  assert.equal(r.body.validated, true)
  assert.equal(r.body.until, T0 + 3 * DAY + 7 * DAY)
  assert.equal(r.body.earned, 7)
  await verifyToken(r.body.token, B.install)
  const a = await welcome(A, T0 + 2 * DAY)
  assert.equal(a.body.ok, 1)
  assert.equal(a.body.pending, 0)
  assert.equal(a.body.earned, 5)
  assert.equal(a.body.until, T0 + 8 * DAY)
})

await check("a validated friend counts once only", async () => {
  await welcome(B, T0 + 3 * DAY, { networks: 1 })
  await welcome({ ...B, install: hex(16) }, T0 + 4 * DAY, { networks: 1, ref: codeA })
  const a = await welcome(A, T0 + 4 * DAY)
  assert.equal(a.body.ok, 1)
  assert.equal(a.body.earned, 5)
})

await check("the stock of days earned in advance is capped at 365", async () => {
  const R = phone()
  const code = (await welcome(R)).body.code
  const friends = Array.from({ length: 74 }, phone)
  for (const f of friends) await welcome(f, T0, { ref: code })
  // Validated in parallel batches: every increment must count.
  for (let i = 0; i < friends.length; i += 15) {
    await Promise.all(friends.slice(i, i + 15).map(f => useThreeDays(f, T0 + 1 * DAY, 1)))
  }
  const r = await welcome(R, T0 + 2 * DAY)
  assert.equal(r.body.ok, 74)
  assert.equal(r.body.pending, 0)
  // At T0+2d the welcome leaves 1 day: 72 friends bring 360 (stock 361), the 73rd 4, the 74th nothing.
  assert.equal(r.body.earned, 72 * 5 + 4)
  assert.equal(r.body.capped, 1 + 5)
  assert.equal(r.body.stockDays, 365)
  // Once the stock goes down, referrals bring days again.
  const later = phone()
  await welcome(later, T0 + 100 * DAY, { ref: code })
  await useThreeDays(later, T0 + 100 * DAY, 1)
  const r2 = await welcome(R, T0 + 102 * DAY + 3600e3)
  assert.equal(r2.body.earned, 72 * 5 + 4 + 5)
})

await check("a paying referrer's days move the next Stripe charge back, without proration", async () => {
  const P = phone()
  const key = "PAYER-AAAAA-BBBBB-CCCCC"
  await call("/__test/kv", { key: `lic:${key}`, value: { plan: "premium_monthly", subscription: "sub_test", status: "active", periodEnd: subs.sub_test.current_period_end, devices: [{ id: await deviceHash(P.install), seen: T0 }], created: T0 } })
  const code = (await welcome(P, T0, { key })).body.code
  const periodEnd = subs.sub_test.current_period_end
  for (const n of [1, 2]) {
    const f = phone()
    await welcome(f, T0, { ref: code })
    await useThreeDays(f, T0 + DAY * (n - 1), 1)
    const posts = stripeCalls.filter(c => c.method === "POST")
    assert.equal(posts.length, n, "one Stripe update per validated friend")
    assert.equal(posts.at(-1).body.proration_behavior, "none")
    assert.equal(Number(posts.at(-1).body.trial_end), periodEnd + n * 5 * 86400)
  }
  const p = await welcome(P, T0 + 3 * DAY)
  assert.equal(p.body.earned, 10)
  assert.equal(p.body.until, T0 + 3 * DAY, "the gift itself did not grow")
})

await check("a licence key of another phone is not taken for rewards", async () => {
  const X = phone()
  const code = (await welcome(X, T0, { key: "PAYER-AAAAA-BBBBB-CCCCC" })).body.code
  const before = stripeCalls.length
  const f = phone()
  await welcome(f, T0, { ref: code })
  await useThreeDays(f, T0, 1)
  assert.equal(stripeCalls.length, before)
  assert.equal((await welcome(X, T0 + 2 * DAY)).body.earned, 5)
})

await check("the invitation page offers the APK and the app link, and tracks nothing", async () => {
  const r = await fetch(`${origin}/r/${codeA}`, { headers: { "accept-language": "fr-CH" } })
  const html = await r.text()
  assert.equal(r.status, 200)
  assert.ok(html.includes(`mosaik://invite?code=${codeA}`))
  assert.ok(/\.apk|releases/.test(html))
  assert.ok(html.includes("Ouvrir avec mon invitation"))
  assert.equal(r.headers.get("set-cookie"), null)
  const bad = await (await fetch(`${origin}/r/%3Cscript%3E`)).text()
  assert.ok(!bad.includes("<script>"))
})

await check("/admin shows the referral figures", async () => {
  const r = await fetch(`${origin}/admin?key=admin-test`)
  const j = await r.json()
  assert.ok(j.referrals?.totals?.phones >= 80, JSON.stringify(j.referrals?.totals))
  assert.ok(j.referrals.totals.validated >= 79)
  assert.ok(j.referrals.top.length > 0)
  const html = await (await fetch(`${origin}/admin?key=admin-test&format=html`)).text()
  assert.ok(html.includes("Parrainage"))
  assert.equal((await fetch(`${origin}/admin?key=wrong`)).status, 403)
})

await check("the terms describe the programme", async () => {
  const t = (await (await fetch(`${origin}/terms`)).text()).replace(/\s+/g, " ")
  assert.ok(t.includes("aucune valeur en argent") && t.includes("no cash value"))
  assert.ok(t.includes("6bis. Premium offert et parrainage") && t.includes("6a. Free Premium and referrals"))
  assert.ok(t.includes("Classement et bonus du mois") && t.includes("Leaderboard and monthly bonus"))
})

// ---- Each friend's progress, and the leaderboard ----
const TM = Date.UTC(2027, 5, 10, 12) // June 2027: a month of its own for the monthly list
const Q = phone()
let codeQ
await check("the referrer sees each friend's progress and the rules as the server applies them", async () => {
  codeQ = (await welcome(Q, TM)).body.code
  const F1 = phone(), F2 = phone()
  await welcome(F1, TM, { ref: codeQ })
  await welcome(F2, TM + 60e3, { ref: codeQ })
  await useThreeDays(F1, TM, 1)
  const q = (await welcome(Q, TM + 2 * DAY + 3600e3)).body
  assert.deepEqual(q.friends, [{ days: 1, counted: false }, { days: 3, counted: true }])
  assert.equal(q.needDays, 3)
  assert.equal(q.needNetworks, 1)
  assert.equal(q.codeDays, 7)
  assert.equal(q.referrerDays, 5)
  assert.equal(q.capDays, 365)
  assert.deepEqual((await welcome(phone(), TM)).body.friends, [], "no friends yet")
})

const board = (p, now = TM + 3 * DAY) => call("/leaderboard", p, now)
const setMe = (p, extra, now = TM + 3 * DAY) => call("/leaderboard/me", { ...p, ...extra }, now)

await check("leaderboard: this month and all time, ranks, the asking phone's place", async () => {
  const r = await board(Q)
  assert.equal(r.status, 200, JSON.stringify(r.body))
  assert.equal(r.body.month, "2027-06")
  assert.equal(r.body.size, 10)
  assert.equal(r.body.winners, 3)
  assert.equal(r.body.bonusDays, 30)
  // R of the cap test: 74 friends in January and one more in April.
  assert.equal(r.body.topAll[0].n, 75)
  assert.equal(r.body.topAll[0].rank, 1)
  assert.deepEqual(r.body.topMonth.map(e => [e.rank, e.n, e.me]), [[1, 1, true]])
  const me = r.body.me
  assert.equal(me.month, 1)
  assert.equal(me.all, 1)
  assert.equal(me.rankMonth, 1)
  assert.equal(me.show, false, "hidden until the phone asks")
  assert.equal(me.listed, false)
  assert.deepEqual(me.won, [])
  const mine = r.body.topAll.find(e => e.me)
  assert.ok(mine, "the phone is in the all-time list")
  assert.equal(mine.rank, me.rankAll)
  for (const e of r.body.topAll) if (e.n === 1) assert.equal(e.rank, me.rankAll, "ties share a rank")
})

await check("leaderboard: no name by default, no code, device or install exposed", async () => {
  const r = await board(Q)
  const text = JSON.stringify(r.body)
  for (const secret of [codeA, codeQ, Q.device, Q.install, A.device, A.install]) assert.ok(!text.includes(secret), "leaks " + secret)
  assert.ok(!/"(code|dev|device|install|by|lic|created|validated|tag)"/.test(text), text)
  for (const e of [...r.body.topAll, ...r.body.topMonth]) {
    assert.deepEqual(Object.keys(e).sort(), ["me", "n", "name", "rank"])
    assert.equal(e.name, "")
  }
})

await check("leaderboard: a chosen name is shown; links, Mosaik and odd names are refused", async () => {
  assert.equal((await setMe(Q, { show: true, name: "" })).status, 400, "appearing needs a name")
  const ok = await setMe(Q, { show: true, name: "  Dana   K. ".replace(".", "") })
  assert.equal(ok.status, 200, JSON.stringify(ok.body))
  assert.equal(ok.body.me.name, "Dana K")
  assert.equal(ok.body.me.listed, true)
  assert.equal(ok.body.topMonth[0].name, "Dana K", "the cached list follows at once")
  for (const bad of ["www.example.com", "http://x.io", "a", "Mosaik Team", "x".repeat(21), "<b>hi</b>", "me@mail", "wwwexample"]) {
    const r = await setMe(Q, { show: true, name: bad })
    assert.equal(r.status, 400, bad)
  }
  assert.equal((await board(Q)).body.me.name, "Dana K", "a refused name changes nothing")
  assert.equal((await setMe(phone(), { show: true, name: "Nobody" })).status, 404, "an unknown phone")
})

await check("leaderboard: a phone can hide its name again, and come back", async () => {
  const day = TM + 4 * DAY // the name changes of the test above used up today's
  const off = await setMe(Q, { show: false, name: "Dana K" }, day)
  assert.equal(off.status, 200)
  assert.equal(off.body.me.listed, false)
  assert.equal(off.body.me.name, "Dana K", "the name is kept for later")
  assert.ok(!JSON.stringify(off.body.topAll).includes("Dana") && !JSON.stringify(off.body.topMonth).includes("Dana"))
  assert.equal(off.body.topMonth[0].me, true, "still ranked, without its name")
  const on = await setMe(Q, { show: true, name: "Dana K" }, day)
  assert.equal(on.body.me.listed, true)
  assert.equal(on.body.topMonth[0].name, "Dana K")
})

await check("leaderboard: without a device, no place; a bad device is refused", async () => {
  const r = await board({ install: hex(16) })
  assert.equal(r.status, 200)
  assert.equal(r.body.me, null)
  assert.equal((await board({ install: hex(16), device: "nope" })).status, 400)
  assert.equal((await board({ install: "nope" })).status, 400)
})

await check("leaderboard: reads and name changes are limited per day", async () => {
  const day = TM + 20 * DAY
  const codes = []
  for (let i = 0; i < 26; i++) codes.push((await board(Q, day)).status)
  assert.equal(codes.filter(c => c === 200).length, 25, codes.join(","))
  assert.equal(codes.at(-1), 429)
  const Z = phone()
  await welcome(Z, day)
  const names = []
  for (let i = 0; i < 11; i++) names.push((await setMe(Z, { show: true, name: `Zed ${i}` }, day)).status)
  assert.equal(names.slice(0, 10).every(c => c === 200), true, names.join(","))
  assert.equal(names[10], 429)
})

// ---- The monthly bonus ----
/** `n` friends of `code` counted, their 3rd day at `at`. */
async function friendsCounted(code, n, at) {
  for (let i = 0; i < n; i++) {
    const f = phone()
    await welcome(f, at - 2 * DAY, { ref: code })
    await useThreeDays(f, at - 2 * DAY, 1)
  }
}
const monthly = now => call("/__test/monthly", {}, now)
const JULY = Date.UTC(2027, 6, 1, 0, 20)
let X, Y, W
await check("monthly bonus: the top 3 of the month get 30 days, once; ties go to who got there first", async () => {
  X = phone(); Y = phone(); W = phone()
  const codeX = (await welcome(X, TM)).body.code, codeY = (await welcome(Y, TM)).body.code, codeW = (await welcome(W, TM)).body.code
  await friendsCounted(codeX, 2, TM + 5 * DAY)
  await friendsCounted(codeY, 1, TM + 6 * DAY) // 1 friend like Q, reached later than Q
  await friendsCounted(codeW, 1, TM + 7 * DAY) // 4th: nothing
  // A month without referrals pays nobody; a month before the programme's bonus neither.
  assert.deepEqual((await monthly(TM)).body, { month: "2027-05", winners: 0, paid: 0 })
  assert.deepEqual((await monthly(Date.UTC(2026, 11, 1, 0, 20))).body, { month: "2026-11", winners: 0, paid: 0 })
  const before = {}
  for (const [k, p] of Object.entries({ X, Y, W, Q })) before[k] = (await welcome(p, JULY - 3600e3)).body.until
  const r = await monthly(JULY)
  assert.deepEqual(r.body, { month: "2027-06", winners: 3, paid: 3 }, JSON.stringify(r.body))
  const after = {}
  for (const [k, p] of Object.entries({ X, Y, W, Q })) after[k] = (await welcome(p, JULY + 3600e3)).body.until
  for (const k of ["X", "Y", "Q"]) assert.equal(after[k] - Math.max(before[k], JULY), 30 * DAY, k)
  assert.equal(after.W, before.W, "the 4th gets nothing")
  // Run again (the cron of the 2nd, or a retry): nothing more.
  assert.deepEqual((await monthly(JULY + DAY)).body, { month: "2027-06", winners: 3, paid: 0 })
  assert.equal((await welcome(X, JULY + DAY)).body.until, after.X)
})

await check("monthly bonus: last month's winners and the phone's own wins on the leaderboard", async () => {
  const r = await board(Q, JULY + 2 * DAY)
  assert.equal(r.status, 200, JSON.stringify(r.body))
  assert.equal(r.body.month, "2027-07")
  assert.equal(r.body.lastMonth.month, "2027-06")
  assert.deepEqual(r.body.lastMonth.top.map(e => [e.rank, e.n, e.me, e.name]), [[1, 2, false, ""], [2, 1, true, "Dana K"], [3, 1, false, ""]])
  assert.deepEqual(r.body.me.won, [{ month: "2027-06", place: 2 }])
  assert.deepEqual(r.body.topMonth, [], "a new month starts empty")
})

// ---- With Turnstile on: an invitation needs a single-use ticket from the page ----
const PORT2 = PORT + 1
const origin2 = `http://127.0.0.1:${PORT2}`
await startWorker("turnstile", PORT2, `TURNSTILE_SITEKEY = "1x00000000000000000000AA"
TURNSTILE_SECRET = "standin-secret"
TURNSTILE_API = "http://127.0.0.1:${STRIPE_PORT}"
`)
const call2 = (path, body, now = T0) => call(path, body, now, origin2)
const ticket = async code => {
  const r = await fetch(`${origin2}/r/${code}/ticket`, { method: "POST", headers: { "content-type": "application/json", "x-test-now": String(T0) }, body: JSON.stringify({ token: "a-person" }) })
  return (await r.json()).ticket
}

await check("Turnstile on: the page carries the check, a typed code is sent to the page", async () => {
  const R = phone()
  const code = (await call2("/welcome", R)).body.code
  const html = await (await fetch(`${origin2}/r/${code}`)).text()
  assert.ok(html.includes("cf-turnstile") && html.includes("/ticket"))
  const F = phone()
  await call2("/welcome", F)
  const r = await call2("/invite", { ...F, code })
  assert.equal(r.status, 428)
  assert.equal(r.body.page, `${origin2}/r/${code}`)
  // An invitation inside the daily call without a ticket is ignored.
  assert.equal((await call2("/welcome", { ...F, ref: code })).body.invited, false)
})

await check("Turnstile on: a failed check gives no ticket", async () => {
  const R = phone()
  const code = (await call2("/welcome", R)).body.code
  const r = await fetch(`${origin2}/r/${code}/ticket`, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ token: "a-script" }) })
  assert.equal(r.status, 403)
})

await check("Turnstile on: a ticket works once, for its own code, before it expires", async () => {
  const R = phone()
  const code = (await call2("/welcome", R)).body.code
  const other = (await call2("/welcome", phone())).body.code
  const t = await ticket(code)
  const F = phone(), G = phone(), H = phone()
  await call2("/welcome", F)
  await call2("/welcome", G)
  await call2("/welcome", H)
  assert.equal((await call2("/invite", { ...F, code: other, ticket: t })).status, 428, "another code")
  assert.equal((await call2("/invite", { ...F, code, ticket: t }, T0 + 2 * DAY)).status, 428, "expired")
  assert.equal((await call2("/invite", { ...F, code, ticket: t })).status, 200)
  assert.equal((await call2("/invite", { ...G, code, ticket: t })).status, 428, "used twice")
  const forged = t.replace(/.$/, c => (c === "A" ? "B" : "A"))
  assert.equal((await call2("/invite", { ...H, code, ticket: forged })).status, 428, "forged")
  assert.equal((await call2("/welcome", R)).body.pending, 1)
})

await check("the given Premium shared with the owner's other devices: a token for each, two devices at most, a silent one makes room", async () => {
  const TS = Date.UTC(2027, 8, 1, 12)
  const P = phone()
  assert.equal((await welcome(P, TS)).status, 200)
  const pc1 = hex(16), pc2 = hex(16), pc3 = hex(16)
  const share = (to, now = TS, p = P) => call("/welcome/share", { install: p.install, device: p.device, to }, now)
  const a = await share(pc1)
  assert.equal(a.status, 200, JSON.stringify(a.body))
  const c = await verifyToken(a.body.token, pc1)
  assert.equal(c.e, Math.floor((TS + 3 * DAY) / 1000), "the phone's own days, no more")
  assert.equal((await share(pc1)).status, 200, "asked again: the same device")
  assert.equal((await share(pc2)).status, 200)
  assert.equal((await share(pc3)).status, 429, "a third device")
  // Only an install seen with that phone can share its days (a device hash alone is not enough).
  assert.equal((await call("/welcome/share", { install: hex(16), device: P.device, to: pc3 }, TS)).status, 404)
  assert.equal((await share(P.install)).status, 400, "with itself")
  // pc2 keeps asking, pc1 goes silent for a month: pc3 takes pc1's place.
  assert.equal((await share(pc2, TS + 20 * DAY)).status, 200)
  assert.equal((await share(pc3, TS + 31 * DAY)).status, 200)
  // No days left: no token.
  assert.deepEqual((await share(pc2, TS + 40 * DAY)).body, {})
})

if (process.exitCode) console.log("\n--- wrangler log (end) ---\n" + log.slice(-4000))
console.log(`\n${passed} passed${process.exitCode ? ", some FAILED" : ""}`)
stop()
process.exit(process.exitCode || 0)
