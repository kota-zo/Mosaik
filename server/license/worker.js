import PRIVACY from "../../android/app/src/rust/assets/PRIVACY.txt"
import TERMS from "../../android/app/src/rust/assets/TERMS.txt"
import { linkRoute } from "./relay.js"
import { referralSettings, VALID_DAYS, welcome, shareGift, invite, invitePage, invitationTicket, referralStats, allow, addressKey, leaderboard, leaderboardMe, monthlyBonus } from "./referral.js"
import { seatsOf, onLicence } from "./seats.js"
import { langOf, stripeLocale, TEXT } from "./pages.js"
export { LinkRelay } from "./relay.js"
export { LicenceSeats } from "./seats.js"
export { Referrals } from "./referral.js"
// Omnichat premium licences: Stripe Checkout in, Ed25519-signed licence tokens out.
//
// The app never trusts itself: its native engine checks each token's signature with the
// public key built into it, that the token is for this install, and that the APK is signed
// with Omnichat's own key. This Worker is the only thing that can sign tokens.
//
// Bindings (wrangler.toml / secrets):
//   LICENSES            KV namespace
//   LINK_RELAY          Durable Object: the paired devices' relay (relay.js), /link/<room>
//   SEATS_DO            Durable Object: the phones on each licence (seats.js), one per key
//   REFERRALS_DO        Durable Object: the welcome Premium and the referral programme
//                       (referral.js, its own settings there): /welcome, /invite, /r/<CODE>,
//                       /leaderboard; the cron pays the monthly bonus of the best referrers
//   STRIPE_SECRET       Stripe secret key (sk_live_… or sk_test_…)
//   STRIPE_WEBHOOK      Stripe webhook signing secret (whsec_…)
//   SIGNING_KEY         Ed25519 private key, PKCS#8, base64
//   PRICES              JSON {plan: Stripe price ID}, plan = "<tier>_<period>": plus_monthly,
//                       plus_yearly, premium_monthly, premium_yearly, privacy_monthly,
//                       privacy_yearly. Subscriptions only: a "…_lifetime" entry is ignored (no
//                       lifetime plan is sold any more; those already sold stay valid, see PLAN_RE)
//   REGIONAL_PRICES     JSON (optional) lower prices by country group: {"b": {plan: price ID},
//                       "c": {…}}; "b" = upper-middle-income countries, "c" = lower-middle and
//                       low-income ones (REGION_COUNTRIES in this file). Chosen from the country
//                       Cloudflare sees, in /plans and at checkout; a plan the group has no price
//                       for keeps its PRICES one. The group stays with the licence: plan changes
//                       in the subscription page offer its prices only
//   REGION_COUNTRIES    JSON (optional) {group: ["NG", "IN", …]} in place of the lists here
//   ORIGIN              this Worker's public URL, e.g. https://license.example.org
//   ORIGINS             (optional) its other public URLs, comma-separated: the Workers that pass
//                       every request on to this one (proxy.js); reached through one of them,
//                       its links (payment pages, invitations, terms) use that one
//   TRIALS              JSON {plan: free trial days}, e.g. {"plus_monthly": 30}; one trial per phone
//   PROMO               JSON (optional) an offer on the first month, e.g. Christmas:
//                       {"coupon": "<Stripe coupon ID>", "plans": ["plus_monthly", "premium_monthly"],
//                       "from": "2026-12-10", "until": "2026-12-31", "name": "christmas",
//                       "title": {"en": "Christmas offer", "fr": "Offre de Noël"}}.
//                       "title" (optional): the badge's title by language (or one text for all);
//                       the apps take their language's, then "en", then their own text for
//                       "name" ("christmas": "Christmas offer", anything else: "Special offer").
//                       The coupon is made in Stripe with duration "once" (the first paid month
//                       only, after a trial if there is one) or "repeating" for 2 to 12 months
//                       (e.g. 3 months at -50 %); its reduction and months are read from Stripe.
//                       Shown in /plans and applied at checkout from "from" to "until" (UTC days,
//                       both included); monthly plans only. No coupon or another duration: no offer
//   TRIAL_CODES         JSON {CODE: {days, tier, max, until}}: free trials WITHOUT a card (beta
//                       testers), e.g. {"BETA1": {"days": 7, "tier": "premium", "max": 300,
//                       "until": "2027-01-31"}}; one per phone (hashed Android ID) and per install
//   TRIAL_SHARE         percent of phones offered the trial (default 100): a fixed random draw per
//                       phone, so raising it later offers it to more people, not all at once
//   AUTOMATIC_TAX       "1" to let Stripe Tax compute VAT
//   MAX_DEVICES         devices per licence (default 3)
//   NEW_DEVICES_PER_MONTH  phones a licence may take in 30 days, replacements included (default
//                       6): a key posted online can't go round a crowd of phones
//   REPORTS_PER_IP, SUGGESTIONS_PER_IP, TRIALS_PER_IP  daily limits per connection (20, 30, 5)
//   CHECKOUTS_PER_IP, SESSION_LOOKUPS_PER_IP  daily limits per connection on calls that reach
//                       Stripe: checkouts opened, unknown sessions looked up (30, 60)
//   ADMIN_KEY           secret: reads problem reports and network suggestions at /admin?key=…,
//                       and reads or replaces the popups at /admin/popups?key=… (tools/popups.mjs)
//                       and writes messages to one phone at /admin/messages (tools/messages.mjs)
//   LEGAL_NAME, LEGAL_ADDRESS, LEGAL_EMAIL  secrets: the publisher's legal notice, shown only at
//                       /legal after a tap (never in the source, the APK, the terms or the logs)
//   WHERE_DOC           (optional) the signed document saying where the server moved
//                       (tools/server-move.mjs), served at /where; apps follow it (engine server.rs)
//   DISCORD_IDEAS_WEBHOOK  secret (optional): a Discord webhook; each idea is also posted there
//                       (the team's private channel), with its text and note only

const TOKEN_DAYS = 14 // a token works offline this long; the app renews it before
const GRACE_DAYS = 3 // after a subscription period ends, while Stripe retries the payment
const TRIAL_KEEP = 2 * 365 * 86400 // seconds a phone's or a card's past trial is remembered (privacy policy: 2 years)

export default {
  // The cron (wrangler.toml [triggers]): the monthly bonus of the best referrers (referral.js).
  async scheduled(controller, env, ctx) {
    ctx.waitUntil(monthlyBonus(env, helpers(env), controller.scheduledTime)
      .then(r => console.log("monthly bonus", JSON.stringify(r)))
      .catch(e => console.log("monthly bonus failed", e && e.message)))
  },
  async fetch(req, env) {
    const url = new URL(req.url)
    // Reached through another of its names (proxy.js): the links it makes keep that name.
    if (url.origin !== env.ORIGIN && originsOf(env).includes(url.origin)) env = { ...env, ORIGIN: url.origin }
    // The paired devices' relay: a WebSocket, outside the JSON API (relay.js).
    if (url.pathname.startsWith("/link/")) return linkRoute(req, env, url)
    try {
      if (req.method === "GET" && url.pathname === "/where") {
        return env.WHERE_DOC ? new Response(env.WHERE_DOC, { headers: { "content-type": "text/plain", "cache-control": "public, max-age=3600" } }) : new Response("", { status: 404 })
      }
      if (req.method === "POST" && url.pathname === "/checkout") return await checkout(req, env)
      if (req.method === "GET" && url.pathname === "/done") return await done(url, req, env)
      if (req.method === "GET" && url.pathname === "/cancel") return cancelled(req, url)
      if (req.method === "POST" && url.pathname === "/claim") return await claim(req, env)
      if (req.method === "POST" && url.pathname === "/trial") return await trial(req, env)
      if (req.method === "POST" && url.pathname === "/popups") return await popupsFor(req, env)
      if (url.pathname === "/admin/popups") return await adminPopups(req, url, env)
      if (url.pathname === "/admin/messages") return await adminMessages(req, url, env)
      if (req.method === "GET" && url.pathname.startsWith("/beta/")) return betaPage(url, req, env)
      if (req.method === "POST" && url.pathname === "/welcome") return await welcome(req, env, helpers(env))
      if (req.method === "POST" && url.pathname === "/welcome/share") return await shareGift(req, env, helpers(env))
      if (req.method === "POST" && url.pathname === "/invite") return await invite(req, env, helpers(env))
      if (req.method === "POST" && url.pathname === "/leaderboard") return await leaderboard(req, env, helpers(env))
      if (req.method === "POST" && url.pathname === "/leaderboard/me") return await leaderboardMe(req, env, helpers(env))
      if (req.method === "GET" && url.pathname.startsWith("/r/")) return await invitePage(url, req, env)
      if (req.method === "POST" && /^\/r\/[^/]+\/ticket$/.test(url.pathname)) return await invitationTicket(url, req, env, helpers(env))
      if (testMode(env) && req.method === "POST" && url.pathname === "/__test/kv") return await testKv(req, env)
      if (testMode(env) && req.method === "POST" && url.pathname === "/__test/hash") return json({ hash: await hash(String((await body(req)).install || "")) })
      if (testMode(env) && req.method === "POST" && url.pathname === "/__test/monthly") return json(await monthlyBonus(env, helpers(env), helpers(env).now(req)))
      if (req.method === "POST" && url.pathname === "/activate") return await activate(req, env)
      if (req.method === "POST" && url.pathname === "/refresh") return await refresh(req, env)
      if (req.method === "POST" && url.pathname === "/portal") return await portal(req, env)
      if (req.method === "GET" && url.pathname === "/back") return back(req, url)
      if (req.method === "POST" && url.pathname === "/webhook") return await webhook(req, env)
      if (req.method === "GET" && url.pathname === "/privacy") return legal(PRIVACY)
      if (req.method === "GET" && url.pathname === "/terms") return legal(TERMS)
      if (req.method === "GET" && url.pathname === "/legal") return legalNotice(req, url)
      if (req.method === "POST" && url.pathname === "/legal") return await legalIdentity(req, env)
      // The plans offered to this phone: the install ID in a POST's body (current apps, kept
      // out of request logs), or in the address of a GET (older apps still in use).
      if (req.method === "POST" && url.pathname === "/plans") return await listPlans(env, String((await body(req, 4096)).install || ""), req)
      if (req.method === "GET" && url.pathname === "/plans") return await listPlans(env, url.searchParams.get("install") || "", req)
      if (req.method === "POST" && url.pathname === "/report") return await report(req, env)
      if (req.method === "POST" && url.pathname === "/suggest") return await suggest(req, env)
      if (req.method === "POST" && url.pathname === "/forget") return await forget(req, env)
      if (req.method === "POST" && url.pathname === "/events") return await ingestEvents(req, env)
      if (req.method === "POST" && url.pathname === "/site") return await siteEvent(req, env)
      if (req.method === "GET" && url.pathname === "/admin") return await admin(req, url, env)
      return json({ error: "not found" }, 404)
    } catch (e) {
      if (e instanceof Problem) return json({ error: e.message }, e.status)
      console.log("error", e && e.stack || e)
      return json({ error: "server error" }, 500)
    }
  },
}

/** The privacy policy or the terms, as plain text (the same files the app shows). Open to anyone,
 *  but kept out of search engines: the terms carry the seller's legal notice (name, address). */
function legal(text) {
  return new Response(text, { headers: {
    "content-type": "text/plain; charset=utf-8", "cache-control": "public, max-age=3600",
    "x-robots-tag": "noindex, noarchive",
  } })
}

// ---- The legal notice ----
//
// Swiss law (UCA art. 3 para. 1 let. s) asks whoever sells online to give their identity and a
// contact address, easily reached. They are kept as secrets of this Worker, and only here: the
// terms and the privacy policy point to this page. The page itself carries no identity: a tap
// asks for it (a POST), so search engines, archives and address scrapers that follow links don't
// get it, and each connection may ask a few times a day.

function legalNotice(req, url) {
  const lang = langOf(req, url)
  const x = TEXT[lang]
  const t = { title: x.legalTitle, lead: x.legalLead, show: x.legalShow, wait: x.legalWait, fail: x.legalFail, name: x.legalName, address: x.legalAddress, email: x.legalEmail, terms: x.terms, privacy: x.privacy }
  const html = `<!doctype html><html lang="${lang}"><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<meta name="robots" content="noindex,noarchive,nosnippet,noimageindex"><title>Mosaik · ${t.title}</title>
<style>body{font:17px/1.5 system-ui,sans-serif;max-width:32em;margin:10vh auto;padding:0 20px;background:#0b0b10;color:#eee}
button{font:inherit;padding:12px 22px;border-radius:24px;border:0;background:#7c5cff;color:#fff;cursor:pointer}dt{color:#999;font-size:15px;margin-top:12px}dd{margin:0;white-space:pre-line}a{color:#a99bff}</style>
<h1>${t.title}</h1><p>${t.lead}</p><div id="out"><button id="b">${t.show}</button></div>
<p style="margin-top:32px;font-size:15px"><a href="/terms">${t.terms}</a> · <a href="/privacy">${t.privacy}</a></p>
<script>document.getElementById("b").onclick=async function(){this.disabled=true;this.textContent=${JSON.stringify(t.wait)}
const o=document.getElementById("out");try{const r=await fetch("/legal",{method:"POST",headers:{"content-type":"application/json"},body:"{}"});const j=await r.json();if(!r.ok)throw 0
const dl=document.createElement("dl");for(const[k,v]of[[${JSON.stringify(t.name)},j.name],[${JSON.stringify(t.address)},j.address],[${JSON.stringify(t.email)},j.email]]){if(!v)continue
const dt=document.createElement("dt");dt.textContent=k;const dd=document.createElement("dd");dd.textContent=v;dl.append(dt,dd)}o.replaceChildren(dl)}catch(e){o.textContent=${JSON.stringify(t.fail)}}}</script></html>`
  return new Response(html, { headers: {
    "content-type": "text/html; charset=utf-8", "cache-control": "public, max-age=3600", vary: "accept-language",
    "x-robots-tag": "noindex, noarchive, nosnippet", "referrer-policy": "no-referrer", "x-frame-options": "DENY",
  } })
}

async function legalIdentity(req, env) {
  const now = helpers(env).now(req)
  if (!await allow(env, `legal:ip:${await addressKey(env, req, now)}`, limitOf(env, "LEGAL_PER_IP", 10), now)) {
    throw new Problem("too many requests from this connection today, try again tomorrow", 429)
  }
  if (!env.LEGAL_NAME || !env.LEGAL_ADDRESS || !env.LEGAL_EMAIL) throw new Problem("not available", 503)
  return new Response(JSON.stringify({ name: env.LEGAL_NAME, address: env.LEGAL_ADDRESS, email: env.LEGAL_EMAIL }), { headers: {
    "content-type": "application/json", "cache-control": "no-store", "x-robots-tag": "noindex, noarchive, nosnippet",
  } })
}

class Problem extends Error {
  constructor(message, status = 400) { super(message); this.status = status }
}

/** The plans on sale: monthly and yearly subscriptions only. */
const SALE_RE = /^(plus|premium|privacy)_(monthly|yearly)$/

/** The plans on sale in a price group ("" everywhere else): PRICES, with the group's own price
 *  (REGIONAL_PRICES) in place of a plan's when it has one. */
function plans(env, region = "") {
  let prices = {}
  try { prices = JSON.parse(env.PRICES || "{}") } catch {}
  const own = (region && regionalPrices(env)[region]) || {}
  return Object.entries(prices)
    .filter(([id, price]) => SALE_RE.test(id) && price)
    .map(([id, price]) => {
      const mine = typeof own[id] === "string" && own[id] ? own[id] : ""
      return { id, price: mine || price, region: mine ? region : "", mode: "subscription", trial: trialDays(env, id) }
    })
}

/** Every price of ours, in every group: what a subscription's price is the plan of. */
function allPlans(env) {
  return [plans(env), ...Object.keys(regionalPrices(env)).map(r => plans(env, r).filter(p => p.region === r))].flat()
}

// ---- Prices by country ----
//
// Lower prices where incomes are lower. Group "b": the World Bank's upper-middle-income
// countries; "c": its lower-middle and low-income ones (its classification of July 2025, by
// gross national income per person). High-income countries pay PRICES. REGION_COUNTRIES
// (JSON {group: [country codes]}) replaces these lists.
const REGION_COUNTRIES = {
  b: ["AL", "AM", "AR", "AZ", "BA", "BR", "BW", "BY", "BZ", "CN", "CO", "CU", "CV", "DM", "DO", "DZ", "EC", "FJ", "GA", "GD",
    "GE", "GQ", "GT", "ID", "IQ", "IR", "JM", "JO", "KZ", "LC", "LY", "MD", "ME", "MH", "MK", "MN", "MU", "MV", "MX", "MY",
    "PE", "PY", "RS", "SR", "SV", "TH", "TM", "TO", "TR", "TV", "UA", "VC", "VE", "WS", "XK", "ZA"],
  c: ["AF", "AO", "BD", "BF", "BI", "BJ", "BO", "BT", "CD", "CF", "CG", "CI", "CM", "DJ", "EG", "ER", "ET", "FM", "GH", "GM",
    "GN", "GW", "HN", "HT", "IN", "KE", "KG", "KH", "KI", "KM", "KP", "LA", "LB", "LK", "LR", "LS", "MA", "MG", "ML", "MM",
    "MR", "MW", "MZ", "NA", "NE", "NG", "NI", "NP", "PG", "PH", "PK", "PS", "RW", "SB", "SD", "SL", "SN", "SO", "SS", "ST",
    "SY", "SZ", "TD", "TG", "TJ", "TL", "TN", "TZ", "UG", "UZ", "VN", "VU", "YE", "ZM", "ZW"],
}
const REGION_RE = /^[a-z]$/

/** REGIONAL_PRICES: JSON {group: {plan: Stripe price ID}}, groups of one letter. */
function regionalPrices(env) {
  let o = {}
  try { o = JSON.parse(env.REGIONAL_PRICES || "{}") || {} } catch {}
  return Object.fromEntries(Object.entries(o).filter(([r, v]) => REGION_RE.test(r) && v && typeof v === "object"))
}

function regionCountries(env) {
  try {
    const o = JSON.parse(env.REGION_COUNTRIES || "null")
    if (o && typeof o === "object") return o
  } catch {}
  return REGION_COUNTRIES
}

/** The country Cloudflare sees the visitor in (in test mode, the x-test-country header). */
function countryOf(env, req) {
  let c = String(req?.cf?.country || "").toUpperCase()
  if (testMode(env) && req?.headers.get("x-test-country")) c = req.headers.get("x-test-country").toUpperCase()
  return c
}

/** The visitor's price group, or "" (PRICES) where no group with prices has their country. */
function regionFor(env, req) {
  const c = countryOf(env, req)
  const prices = regionalPrices(env)
  for (const [r, list] of Object.entries(regionCountries(env))) {
    if (prices[r] && Array.isArray(list) && list.includes(c)) return r
  }
  return ""
}

/** Whether a country belongs to a price group (a card's country, after paying). */
function inRegion(env, region, country) {
  const list = regionCountries(env)[region]
  return Array.isArray(list) && list.includes(String(country || "").toUpperCase())
}

function trialDays(env, plan) {
  try { return Math.max(0, parseInt(JSON.parse(env.TRIALS || "{}")[plan] || 0, 10) || 0) } catch { return 0 }
}

// The plans with their prices as Stripe has them, for the app's premium screen.
// One per price group.
const plansCache = {}
/** Where the euro is the money (the euro area and the countries using it). */
const EURO = new Set(["AT", "BE", "CY", "DE", "EE", "ES", "FI", "FR", "GR", "HR", "IE", "IT", "LT", "LU", "LV", "MT", "NL", "PT", "SI", "SK",
  "AD", "MC", "SM", "VA", "ME", "XK", "GP", "MQ", "GF", "RE", "YT", "PM", "BL", "MF", "AX"])

/** The money a visitor pays in, from the country Cloudflare sees: francs in Switzerland and
 *  Liechtenstein, euros in the euro area, dollars elsewhere. Only offered when the price has it
 *  (its "currency options" in Stripe); else the price's own. */
function currencyFor(env, req) {
  const c = countryOf(env, req)
  if (c === "CH" || c === "LI") return "chf"
  if (EURO.has(c)) return "eur"
  return "usd"
}

/** A plan in the visitor's money when its price has it. */
function localPlan(p, cur) {
  const { amounts, ...out } = p
  const a = amounts?.[cur]
  return a != null ? { ...out, amount: a, currency: cur } : out
}

async function listPlans(env, install, req) {
  const body = await stripePlans(env, regionFor(env, req))
  const cur = currencyFor(env, req)
  // The trial is per phone: offered only to the share drawn for it, and only once.
  let trialOk = false
  if (/^[0-9a-f]{32}$/.test(install)) trialOk = await trialOffered(env, await hash(install))
  const promo = promoNow(env, body.promo, Date.now())
  return json({ plans: body.plans.map(p => {
    const out = { ...localPlan(p, cur), trialDays: trialOk ? p.trialDays : 0 }
    if (promo && promoFor(promo, p.id) && promoFits(promo, out.currency)) out.promo = promoOut(promo, out)
    return out
  }) })
}

/** The PROMO setting, or null (unset, unreadable, without a coupon). */
function promoSetting(env) {
  let o
  try { o = JSON.parse(env.PROMO || "null") } catch { return null }
  if (!o || typeof o !== "object" || !/^[A-Za-z0-9_-]{1,64}$/.test(o.coupon || "")) return null
  const day = (d, end) => /^\d{4}-\d{2}-\d{2}$/.test(d || "") ? Date.parse(d + "T00:00:00Z") + (end ? 86400_000 : 0) : NaN
  const from = day(o.from, false), until = day(o.until, true)
  if (!(until > 0)) return null
  return {
    coupon: o.coupon, name: /^[a-z0-9_-]{1,24}$/.test(o.name || "") ? o.name : "offer",
    plans: Array.isArray(o.plans) ? o.plans.filter(x => /_monthly$/.test(x)) : [],
    from: from > 0 ? from : 0, until, title: promoTitle(o.title),
  }
}

/** The badge's title by language code, from a text (for "en") or {code: text}; texts trimmed,
 *  without control characters, at most 40 characters. Empty: the apps' own text. */
function promoTitle(t) {
  const clean = v => typeof v === "string" ? v.replace(/[\u0000-\u001f\u007f]/g, "").trim().slice(0, 40) : ""
  const out = {}
  if (typeof t === "string") { if (clean(t)) out.en = clean(t) }
  else if (t && typeof t === "object") for (const [k, v] of Object.entries(t)) if (/^[a-z]{2}$/.test(k) && clean(v)) out[k] = clean(v)
  return out
}

/** The promo running at [at] (ms), with the coupon as Stripe has it, or null. */
function promoNow(env, coupon, at) {
  const s = promoSetting(env)
  if (!s || !coupon || coupon.id !== s.coupon || at < s.from || at >= s.until) return null
  if (coupon.redeemBy && at >= coupon.redeemBy) return null
  return { ...s, percent: coupon.percent, amountsOff: coupon.amountsOff || {}, months: coupon.months || 1 }
}

function promoFor(promo, plan) { return promo.plans.includes(plan) }

/** A coupon of an amount off works only in the money it has that amount in. */
function promoFits(promo, currency) { return promo.percent > 0 || promo.amountsOff[currency] > 0 }

/** What the app shows: the reduction, the first month's price, until when. */
function promoOut(promo, p) {
  let first = p.amount
  if (promo.percent > 0) first = Math.round(p.amount * (100 - promo.percent) / 100)
  else if (promo.amountsOff[p.currency] > 0) first = Math.max(0, p.amount - promo.amountsOff[p.currency])
  const out = { name: promo.name, percent: promo.percent || 0, firstAmount: first, until: Math.floor(promo.until / 1000) }
  // Months at that price (absent: the first one only, what older apps understand).
  if (promo.months > 1) out.months = promo.months
  if (Object.keys(promo.title).length) out.title = promo.title
  return out
}

/** The promo's coupon from Stripe, still valid: for the first payment ("once") or for its first
 *  2 to 12 months ("repeating"); "forever" is not an offer. */
async function promoCoupon(env) {
  const s = promoSetting(env)
  if (!s) return null
  try {
    const c = await stripe(env, "GET", `/v1/coupons/${encodeURIComponent(s.coupon)}?expand[]=currency_options`)
    if (!c || !c.valid) return null
    const months = c.duration === "once" ? 1 : c.duration === "repeating" ? Number(c.duration_in_months) || 0 : 0
    if (months < 1 || months > 12) return null
    const amountsOff = c.amount_off ? { [c.currency]: c.amount_off } : {}
    for (const [k, o] of Object.entries(c.currency_options || {})) if (o?.amount_off) amountsOff[k] = o.amount_off
    return { id: c.id, percent: Number(c.percent_off) || 0, amountsOff, months, redeemBy: c.redeem_by ? c.redeem_by * 1000 : 0 }
  } catch { return null }
}

/** The other public URLs of this server (ORIGINS), without a trailing slash. */
function originsOf(env) {
  return String(env.ORIGINS || "").split(",").map(o => o.trim().replace(/\/+$/, "")).filter(o => /^https?:\/\/[^/@\s]+$/.test(o))
}

async function trialOffered(env, device) {
  const share = Math.min(100, Math.max(0, parseInt(env.TRIAL_SHARE || "100", 10)))
  const d = new Uint8Array(await crypto.subtle.digest("SHA-256", new TextEncoder().encode("trial-draw:" + device)))
  const draw = ((d[0] << 8) | d[1]) % 100
  if (draw >= share) return false
  return !(await env.LICENSES.get(`trial:${device}`))
}

async function stripePlans(env, region = "") {
  const cached = plansCache[region]
  if (cached && Date.now() - cached.at < 3600_000) return cached.body
  const out = []
  for (const p of plans(env, region)) {
    const pr = await stripe(env, "GET", `/v1/prices/${p.price}?expand[]=product&expand[]=currency_options`)
    // The price in each money it has (Stripe's "currency options"), its own first.
    const amounts = { [pr.currency]: pr.unit_amount }
    for (const [c, o] of Object.entries(pr.currency_options || {})) if (Number.isInteger(o?.unit_amount)) amounts[c] = o.unit_amount
    out.push({
      id: p.id, tier: p.id.split("_")[0], period: p.id.split("_")[1],
      amount: pr.unit_amount, currency: pr.currency, interval: pr.recurring?.interval || "",
      product: pr.product?.name || "", trialDays: p.trial, amounts,
    })
  }
  plansCache[region] = { at: Date.now(), body: { plans: out, promo: await promoCoupon(env) } }
  return plansCache[region].body
}

// --- Checkout ---

async function checkout(req, env) {
  const { plan, install } = await body(req)
  // The price of the visitor's country group, as /plans showed it.
  const region = regionFor(env, req)
  const p = plans(env, region).find(x => x.id === plan)
  if (!p) throw new Problem("unknown plan")
  checkInstall(install)
  // Each checkout is a Stripe call: a script must not open thousands (Stripe's rate limit would
  // then refuse real buyers).
  await stripeBudget(env, req, "checkout", limitOf(env, "CHECKOUTS_PER_IP", 30))
  // The app's language (the engine sends it as Accept-Language): Stripe's page and ours after it.
  const lang = langOf(req, null)
  const form = {
    mode: p.mode,
    "line_items[0][price]": p.price,
    "line_items[0][quantity]": "1",
    success_url: `${env.ORIGIN}/done?session_id={CHECKOUT_SESSION_ID}&lang=${lang}`,
    cancel_url: `${env.ORIGIN}/cancel?lang=${lang}`,
    locale: stripeLocale(lang),
    client_reference_id: install,
    allow_promotion_codes: "true",
    "metadata[plan]": p.id,
  }
  if (p.region) form["metadata[region]"] = p.region
  // A free trial, once per phone: Stripe still takes the card, and charges when it ends
  // unless the subscription is cancelled before.
  const device = await hash(install)
  if (p.trial > 0 && (await trialOffered(env, device))) {
    form["subscription_data[trial_period_days]"] = String(p.trial)
    form["payment_method_collection"] = "always"
    form["metadata[trial_device]"] = device
  }
  // Paid in the visitor's money, as /plans showed it (when the price has it).
  const known = await stripePlans(env, region).catch(() => null)
  const cur = currencyFor(env, req)
  const listed = known?.plans.find(x => x.id === p.id)
  if (listed?.amounts?.[cur] != null && cur !== listed.currency) form.currency = cur
  // The first month's offer (PROMO): Stripe takes either a coupon or promotion codes, not both.
  const promo = promoNow(env, known?.promo, Date.now())
  if (promo && promoFor(promo, p.id) && promoFits(promo, form.currency || listed?.currency || "")) {
    delete form.allow_promotion_codes
    form["discounts[0][coupon]"] = promo.coupon
    form["metadata[promo]"] = promo.name
  }
  if (env.AUTOMATIC_TAX === "1") form["automatic_tax[enabled]"] = "true"
  const s = await stripe(env, "POST", "/v1/checkout/sessions", form)
  return json({ url: s.url, session: s.id })
}

/** The page Stripe sends the buyer back to: it hands the session to the app. */
/** Back from the subscription page: to the app, which reads its licence again. */
function back(req, url) {
  const lang = langOf(req, url)
  const t = TEXT[lang]
  const deep = "omnichat://premium?refresh=1"
  return page(
    "Mosaik",
    t.back,
    `<p><a class="b" href="${deep}">${t.open}</a></p><script>setTimeout(()=>{location.href=${JSON.stringify(deep)}},800)</script>`,
    lang,
  )
}

/** Stripe's page left without paying. */
function cancelled(req, url) {
  const lang = langOf(req, url)
  return page(TEXT[lang].cancelTitle, TEXT[lang].cancel, "", lang)
}

// The page Stripe sends the buyer back to. It shows the licence key itself, so a payment is
// never lost when the app does not open; then it hands the session to the app.
async function done(url, req, env) {
  const lang = langOf(req, url)
  const t = TEXT[lang]
  const session = url.searchParams.get("session_id") || ""
  if (!/^cs_[A-Za-z0-9_]+$/.test(session)) return page("Mosaik", t.badLink, "", lang)
  let key = ""
  try { key = await licenceFor(env, session, req) } catch (e) {
    return page(t.pendingTitle, t.pending, "", lang)
  }
  const deep = `omnichat://premium?session=${encodeURIComponent(session)}`
  return page(
    t.thanks,
    t.paid,
    `<p>${t.key}</p>` +
    `<p style="font:600 20px ui-monospace,monospace;letter-spacing:1px">${key.replace(/[^A-Z0-9-]/g, "")}</p>` +
    `<p><a class="b" href="${deep}">${t.open}</a></p><script>setTimeout(()=>{location.href=${JSON.stringify(deep)}},800)</script>`,
    lang,
  )
}

// --- Licences ---

/** After paying: the app turns its checkout session into a licence for this install. */
async function claim(req, env) {
  const { session, install } = await body(req)
  checkInstall(install)
  const key = await licenceFor(env, session, req)
  // A checkout belongs to the phone that opened it (client_reference_id): another phone that
  // learns the session ID cannot take a seat with it. Other phones join with the licence key.
  const owner = await env.LICENSES.get(`session-install:${session}`)
  if (owner && owner !== install) throw new Problem("purchase made on another phone: use the licence key", 403)
  return await issue(env, key, install)
}

/** The licence a paid checkout session bought, created the first time it is asked for. */
async function licenceFor(env, session, req) {
  if (!/^cs_[A-Za-z0-9_]{1,200}$/.test(session || "")) throw new Problem("bad session")
  let key = await env.LICENSES.get(`session:${session}`)
  if (key) return key
  // Made-up session IDs each cost a Stripe call.
  if (req) await stripeBudget(env, req, "session", limitOf(env, "SESSION_LOOKUPS_PER_IP", 60))
  const s = await stripe(env, "GET", `/v1/checkout/sessions/${session}?expand[]=subscription.default_payment_method`)
  const paid = s.status === "complete" && (s.payment_status === "paid" || s.payment_status === "no_payment_required")
  if (!paid) throw new Problem("payment not complete", 402)
  // Only a checkout this Worker opened buys a licence: any other paid session of the Stripe
  // account (a payment link, another product, a donation) has no plan of ours in its metadata.
  const plan = s.metadata?.plan || ""
  if (!PLAN_RE.test(plan) || (s.mode === "payment") !== plan.endsWith("_lifetime")) throw new Problem("this payment is not a Mosaik plan", 402)
  // The same key whoever asks first (the /done page and the app's /claim may cross): one
  // licence per payment, never two.
  key = await sessionKey(env, session)
  let sub = s.subscription
  // One free trial per card, not only per install (a reinstall gets a new install ID):
  // a card that already had one starts paying now. The card is marked with this session, so the
  // second of two crossing requests doesn't take it for an earlier trial.
  const card = sub?.default_payment_method?.card?.fingerprint
  const cardCountry = sub?.default_payment_method?.card?.country || ""
  if (sub?.status === "trialing" && card) {
    const before = await env.LICENSES.get(`trialcard:${card}`)
    if (before && before !== session) {
      sub = await stripe(env, "POST", `/v1/subscriptions/${sub.id}`, { trial_end: "now", proration_behavior: "none" })
    } else if (!before) {
      await env.LICENSES.put(`trialcard:${card}`, session, { expirationTtl: TRIAL_KEEP })
    }
  }
  // Bought at a country group's price: the group stays with the licence (its plan changes).
  const region = REGION_RE.test(s.metadata?.region || "") ? s.metadata.region : ""
  const lic = {
    plan,
    ...(region ? { region } : {}),
    customer: s.customer || null,
    email: s.customer_details?.email || null,
    subscription: sub?.id || null,
    status: sub ? sub.status : "active",
    periodEnd: sub ? periodEnd(sub) : null,
    devices: [],
    created: Date.now(),
  }
  await env.LICENSES.put(`lic:${key}`, JSON.stringify(lic))
  await env.LICENSES.put(`session:${session}`, key)
  if (s.client_reference_id) await env.LICENSES.put(`session-install:${session}`, s.client_reference_id)
  if (s.metadata?.trial_device) await env.LICENSES.put(`trial:${s.metadata.trial_device}`, String(Date.now()), { expirationTtl: TRIAL_KEEP })
  if (lic.subscription) await env.LICENSES.put(`sub:${lic.subscription}`, key)
  // Counted here, once per payment (the app never knew when a checkout ended): a purchase,
  // or a trial when Stripe's trial runs first.
  if (sub?.status === "trialing") serverPoint(env, "trial_started", "stripe", plan)
  else serverPoint(env, "purchase_completed", plan, plan)
  // Bought with the first month's offer (PROMO): counted apart, to see what it brings.
  if (/^[a-z0-9_-]{1,24}$/.test(s.metadata?.promo || "")) serverPoint(env, "promo_used", s.metadata.promo, plan)
  // A group's price paid with a card from elsewhere (a VPN, or someone travelling): only
  // counted, to see whether it happens, never refused.
  if (region) {
    serverPoint(env, "regional_price", region, plan)
    if (cardCountry && !inRegion(env, region, cardCountry)) serverPoint(env, "regional_card_elsewhere", region, plan)
  }
  return key
}

/**
 * The buyer's own subscription page on Stripe: change plan (Stripe shows what it costs and asks
 * to confirm), cancel, change the card, invoices. With a plan, it opens straight on the
 * confirmation of that change. Only a phone of the licence may open it.
 */
async function portal(req, env) {
  const { key: raw, install, plan } = await body(req)
  checkInstall(install)
  const key = normKey(raw)
  const lic = JSON.parse((await env.LICENSES.get(`lic:${key}`)) || "null")
  if (!lic) throw new Problem("unknown licence key", 404)
  if (!await onLicence(env, key, lic, await hash(install))) throw new Problem("this phone is not on this licence", 403)
  if (!lic.customer) throw new Problem("no Stripe customer for this licence")
  const lang = langOf(req, null)
  // The plans of the licence's price group: a change of plan stays in it.
  const region = REGION_RE.test(lic.region || "") ? lic.region : ""
  const form = {
    customer: lic.customer,
    return_url: `${env.ORIGIN}/back?lang=${lang}`,
    locale: stripeLocale(lang),
    configuration: await portalConfig(env, region),
  }
  if (plan) {
    const p = plans(env, region).find(x => x.id === plan && x.mode === "subscription")
    if (!p) throw new Problem("unknown plan")
    if (!lic.subscription) throw new Problem("this licence is not a subscription")
    const sub = await stripe(env, "GET", `/v1/subscriptions/${lic.subscription}`)
    const item = sub.items?.data?.[0]?.id
    if (!item) throw new Problem("subscription without item", 500)
    form["flow_data[type]"] = "subscription_update_confirm"
    form["flow_data[subscription_update_confirm][subscription]"] = lic.subscription
    form["flow_data[subscription_update_confirm][items][0][id]"] = item
    form["flow_data[subscription_update_confirm][items][0][price]"] = p.price
    form["flow_data[after_completion][type]"] = "redirect"
    form["flow_data[after_completion][redirect][return_url]"] = `${env.ORIGIN}/back?lang=${lang}`
  }
  const s = await stripe(env, "POST", "/v1/billing_portal/sessions", form)
  return json({ url: s.url })
}

/** The portal's settings: plan changes between our prices (prorated, paid at once), cancel at
 *  period end. One per price group, so the portal offers each buyer their group's prices only. */
async function portalConfig(env, region = "") {
  const prices = plans(env, region).filter(p => p.mode === "subscription")
  const sig = prices.map(p => p.price).sort().join(",")
  const name = region ? `portal_config:${region}` : "portal_config"
  const cached = JSON.parse((await env.LICENSES.get(name)) || "null")
  if (cached && cached.sig === sig) return cached.id
  // Stripe wants the prices grouped by product.
  const byProduct = {}
  for (const p of prices) {
    const pr = await stripe(env, "GET", `/v1/prices/${p.price}`)
    ;(byProduct[pr.product] ||= []).push(p.price)
  }
  const form = {
    "business_profile[headline]": "Mosaik",
    "features[subscription_update][enabled]": "true",
    "features[subscription_update][default_allowed_updates][0]": "price",
    "features[subscription_update][proration_behavior]": "always_invoice",
    "features[subscription_cancel][enabled]": "true",
    "features[subscription_cancel][mode]": "at_period_end",
    "features[payment_method_update][enabled]": "true",
    "features[invoice_history][enabled]": "true",
  }
  Object.entries(byProduct).forEach(([product, ids], i) => {
    form[`features[subscription_update][products][${i}][product]`] = product
    ids.forEach((id, j) => { form[`features[subscription_update][products][${i}][prices][${j}]`] = id })
  })
  const c = await stripe(env, "POST", "/v1/billing_portal/configurations", form)
  await env.LICENSES.put(name, JSON.stringify({ id: c.id, sig }))
  return c.id
}

/** The plan a Stripe price belongs to, in any price group ("" when it is none of ours). */
function planOfPrice(env, price) {
  return allPlans(env).find(p => p.price === price)?.id || ""
}

/** On another phone, or after reinstalling: the licence key the buyer kept. */
async function activate(req, env) {
  const { key: raw, install } = await body(req)
  checkInstall(install)
  const key = normKey(raw)
  // Read the subscription from Stripe now: back from the subscription page, the change may
  // not have reached us by webhook yet.
  const lic = JSON.parse((await env.LICENSES.get(`lic:${key}`)) || "null")
  if (lic?.subscription) {
    const sub = await stripe(env, "GET", `/v1/subscriptions/${lic.subscription}`).catch(() => null)
    if (sub) {
      const plan = planOfPrice(env, sub.items?.data?.[0]?.price?.id)
      await update(env, key, l => { l.status = sub.status; l.periodEnd = periodEnd(sub); if (plan) l.plan = plan })
    }
  }
  return await issue(env, key, install)
}

/** The app renews its token now and then (it lasts TOKEN_DAYS). */
async function refresh(req, env) {
  const { key, install } = await body(req)
  checkInstall(install)
  return await issue(env, normKey(key), install, true)
}

// ---- Free trials without a card (beta testers) ----
//
// A code from TRIAL_CODES gives `days` of a tier to a phone that never had one. The phone is
// told apart by a hash of its Android ID (kept across reinstalls), hashed again here; the
// install too. Nothing else is kept: no name, no email, no card.

function trialCodes(env) {
  try { return JSON.parse(env.TRIAL_CODES || "{}") } catch { return {} }
}

async function trial(req, env) {
  const { code, install, device } = await body(req)
  checkInstall(install)
  if (!/^[a-f0-9]{64}$/.test(device || "")) throw new Problem("bad device id")
  const name = String(code || "").trim().toUpperCase()
  // "POPUP:<id>": the trial a popup offers (its "trial" settings), no code to type.
  const c = name.startsWith("POPUP:") ? await popupTrial(env, name.slice(6)) : trialCodes(env)[name]
  if (!c || typeof c !== "object") throw new Problem("this code doesn't exist", 404)
  if (c.until && Date.now() > Date.parse(c.until)) throw new Problem("this code has ended", 410)
  const phone = await hash(`trial:${device}`)
  const inst = await hash(install)
  // A popup's trial only for whom the popup is shown: from its start date, in its share.
  if (c.from && Date.now() < Date.parse(c.from)) throw new Problem("this offer hasn't started", 403)
  if (c.share != null && c.share < 100 && !(await inShare(c.id, inst, c.share))) throw new Problem("this offer isn't for this phone", 403)
  // A code: one free trial per phone, ever. A popup's trial is a gift of its own: each popup
  // once per phone, whatever trial the phone had before (beta testers get it too).
  const popup = name.startsWith("POPUP:")
  const seenPhone = popup ? `trialpopup:${name}:${phone}` : `trialphone:${phone}`
  const seenInst = popup ? `trialpopup:${name}:i:${inst}` : `trialinstall:${inst}`
  if (await env.LICENSES.get(seenPhone) || await env.LICENSES.get(seenInst)) {
    throw new Problem("this phone already had its free trial", 409)
  }
  const used = parseInt((await env.LICENSES.get(`trialcount:${name}`)) || "0", 10)
  if (c.max && used >= c.max) throw new Problem("this code was used by as many people as it allows", 410)
  // Made-up Android ID hashes: a few trials a day per connection.
  const now0 = helpers(env).now(req)
  if (!await allow(env, `trial:ip:${await addressKey(env, req, now0)}`, limitOf(env, "TRIALS_PER_IP", 5), now0)) {
    throw new Problem("too many trials from this connection today, try again tomorrow", 429)
  }
  const days = Math.min(Math.max(parseInt(c.days || 7, 10), 1), 31)
  const tier = ["plus", "premium", "privacy"].includes(c.tier) ? c.tier : "premium"
  const key = newKey()
  const now = Date.now()
  await env.LICENSES.put(`lic:${key}`, JSON.stringify({
    plan: `${tier}_trial`, customer: null, email: null, subscription: null, status: "active",
    until: now + days * 86400e3, code: name, devices: [], created: now,
  }))
  // Kept a year: long enough that the same phone can't start over.
  const year = { expirationTtl: 365 * 86400 }
  await env.LICENSES.put(seenPhone, String(now), year)
  await env.LICENSES.put(seenInst, String(now), year)
  await env.LICENSES.put(`trialcount:${name}`, String(used + 1))
  serverPoint(env, "trial_started", popup ? "popup" : "code", `${tier}_trial`)
  return await issue(env, key, install)
}

/** The link given to testers (Discord doesn't open app links): a page with one button. */
function betaPage(url, req, env) {
  const lang = langOf(req, url)
  const t = TEXT[lang]
  const code = decodeURIComponent(url.pathname.slice("/beta/".length)).trim().toUpperCase()
  const c = trialCodes(env)[code]
  const days = c ? Math.min(Math.max(parseInt(c.days || 7, 10), 1), 31) : 0
  const open = `omnichat://premium?trial=${encodeURIComponent(code)}`
  const esc = t => String(t).replace(/[&<>"]/g, ch => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" }[ch]))
  const text = c ? t.beta.replace("{code}", esc(code)).replace("{days}", days) : t.betaNone
  const html = `<!doctype html><html lang="${lang}"><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>${t.betaTitle}</title><style>body{font:17px/1.5 system-ui,sans-serif;max-width:30em;margin:12vh auto;padding:0 20px;background:#111;color:#eee}
a.b{display:block;text-align:center;background:#0a84ff;color:#fff;padding:14px;border-radius:14px;text-decoration:none;font-weight:600;margin-top:24px}</style>
<h1>${t.betaTitle}</h1><p>${text}</p>${c ? `<a class="b" href="${esc(open)}">${t.betaOpen}</a>` : ""}`
  return new Response(html, { headers: { "content-type": "text/html; charset=utf-8", "cache-control": "no-store" } })
}

// ---- Popups ----
//
// Screens shown once in the app, chosen here so they can change without a new version: a
// message ("Mosaik is better with friends" and a share button), or a free Premium trial
// offered with one tap. They are kept in KV under "popups" (set with tools/popups.mjs);
// without it, DEFAULT_POPUPS. A popup:
//   id          unique, also how the app remembers it was shown
//   emoji, image (https), title, text, button, later: texts are a string or {en, fr, de, …}
//   action      "trial" (the "trial" settings: {days, tier, max}), "share" (share_text, with
//               the link in it), "url" (url), "premium" (the Premium screen), "invite" (the
//               app's invitation screen; app versionCode 18 and later) or "close"
//   texts may say {invitee} and {referrer}: the referral days (REF_INVITEE_DAYS, REF_REFERRER_DAYS),
//               and {need}: the days of use before a friend counts
//   tiers       who sees it: ["free"], ["free", "plus"]… (default: everyone)
//   min_version, max_version  the app's versionCode (0: no limit)
//   min_days    days since the app was installed
//   from, until dates (ISO); share: percent of phones (a fixed draw per phone)
//   repeat_days 0 (default): once; else shown again after so many days

const DEFAULT_POPUPS = [
  {
    id: "trial-beta2",
    emoji: "🎁",
    title: {
      en: "7 days of Premium, on us", fr: "7 jours de Premium offerts", de: "7 Tage Premium geschenkt",
      es: "7 días de Premium de regalo", it: "7 giorni di Premium in regalo", pt: "7 dias de Premium de presente",
    },
    text: {
      en: "Thanks for testing Mosaik! Try every Premium feature free for the next 7 days: ghost mode, saved media, scheduled messages and more. No card, nothing to cancel.",
      fr: "Merci de tester Mosaik ! Profitez de tout Premium gratuitement pendant 7 jours : mode fantôme, médias enregistrés, messages programmés et le reste. Sans carte, rien à résilier.",
      de: "Danke, dass du Mosaik testest! Probiere 7 Tage lang alle Premium-Funktionen gratis aus: Geistermodus, gespeicherte Medien, geplante Nachrichten und mehr. Ohne Karte, nichts zu kündigen.",
      es: "¡Gracias por probar Mosaik! Prueba gratis todas las funciones Premium durante 7 días: modo fantasma, archivos guardados, mensajes programados y más. Sin tarjeta, nada que cancelar.",
      it: "Grazie per provare Mosaik! Prova gratis tutte le funzioni Premium per 7 giorni: modalità fantasma, media salvati, messaggi programmati e altro. Senza carta, niente da disdire.",
      pt: "Obrigado por testar o Mosaik! Experimente grátis todos os recursos Premium por 7 dias: modo fantasma, mídias salvas, mensagens agendadas e mais. Sem cartão, nada para cancelar.",
    },
    button: { en: "Start my 7 days", fr: "Activer mes 7 jours", de: "Meine 7 Tage starten", es: "Activar mis 7 días", it: "Attiva i miei 7 giorni", pt: "Ativar meus 7 dias" },
    later: { en: "Not now", fr: "Plus tard", de: "Nicht jetzt", es: "Ahora no", it: "Non ora", pt: "Agora não" },
    action: "trial",
    trial: { days: 7, tier: "premium", max: 0 },
    tiers: ["free"],
    min_version: 17,
  },
  // Inviting friends, a few days after the install (the app knows it well enough by then),
  // and again every month for whoever hasn't. The deal first, in plain words.
  {
    id: "invite-friends",
    emoji: "🎁",
    title: {
      en: "Get Premium for free", fr: "Obtenez Premium gratuitement", de: "Hol dir Premium gratis",
      es: "Consigue Premium gratis", it: "Ottieni Premium gratis", pt: "Ganhe o Premium grátis",
    },
    text: {
      en: "Invite friends to Mosaik: you get {referrer} days of Premium for each friend who uses it for {need} days. They get {invitee} days too. No card, nothing to buy.",
      fr: "Invitez des amis sur Mosaik : vous recevez {referrer} jours de Premium pour chaque ami qui l’utilise {need} jours. Lui aussi reçoit {invitee} jours. Sans carte, rien à acheter.",
      de: "Lade Freunde zu Mosaik ein: Du bekommst {referrer} Tage Premium für jeden Freund, der es {need} Tage nutzt. Er bekommt auch {invitee} Tage. Ohne Karte, nichts zu kaufen.",
      es: "Invita a amigos a Mosaik: recibes {referrer} días de Premium por cada amigo que lo use {need} días. Él también recibe {invitee} días. Sin tarjeta, nada que comprar.",
      it: "Invita amici su Mosaik: ricevi {referrer} giorni di Premium per ogni amico che lo usa per {need} giorni. Anche lui riceve {invitee} giorni. Senza carta, niente da comprare.",
      pt: "Convide amigos para o Mosaik: você ganha {referrer} dias de Premium por cada amigo que usar o app por {need} dias. Ele também ganha {invitee} dias. Sem cartão, nada para comprar.",
    },
    button: { en: "Invite friends", fr: "Inviter des amis", de: "Freunde einladen", es: "Invitar amigos", it: "Invita amici", pt: "Convidar amigos" },
    later: { en: "Later", fr: "Plus tard", de: "Später", es: "Más tarde", it: "Più tardi", pt: "Mais tarde" },
    action: "invite",
    min_version: 18,
    min_days: 4,
    repeat_days: 30,
  },
]

async function popupList(env) {
  const raw = await env.LICENSES.get("popups")
  if (!raw) return DEFAULT_POPUPS
  try { const v = JSON.parse(raw); return Array.isArray(v) ? v : DEFAULT_POPUPS } catch { return DEFAULT_POPUPS }
}

/** A text in the phone's language (English, else the first one given). */
function inLang(t, lang) {
  if (t == null) return ""
  if (typeof t === "string") return t
  return t[lang] || t.en || Object.values(t)[0] || ""
}

async function popupsFor(req, env) {
  const { install, lang, version, tier, days, device } = await body(req)
  checkInstall(install)
  const l = /^[a-z]{2}$/.test(lang || "") ? lang : "en"
  const v = parseInt(version || 0, 10) || 0
  const t = ["free", "plus", "premium", "privacy"].includes(tier) ? tier : "free"
  const now = Date.now()
  const inst = await hash(install)
  // A phone that already had its free trial isn't offered another one.
  // Whether this phone already took a popup's trial (each popup once per phone).
  const phone = /^[a-f0-9]{64}$/.test(device || "") ? await hash(`trial:${device}`) : ""
  const hadTrial = async id => !phone || !!(await env.LICENSES.get(`trialpopup:POPUP:${String(id).toUpperCase()}:${phone}`))
  // Messages written to this phone first (a reply to its report or idea): each once, like a popup.
  const out = await messagePopups(env, install, l)
  for (const p of await popupList(env)) {
    if (!p || !/^[a-z0-9_.-]{1,60}$/i.test(p.id || "")) continue
    if (p.tiers && !p.tiers.includes(t)) continue
    if (p.min_version && v < p.min_version) continue
    if (p.max_version && v > p.max_version) continue
    if (p.min_days && (parseInt(days || 0, 10) || 0) < p.min_days) continue
    if (p.from && now < Date.parse(p.from)) continue
    if (p.until && now > Date.parse(p.until)) continue
    if (p.share != null && p.share < 100 && !(await inShare(p.id, inst, p.share))) continue
    if (p.action === "trial" && (!p.trial || await hadTrial(p.id))) continue
    // An invitation popup only while the programme runs, and only to apps that open the screen.
    if (p.action === "invite" && (env.REFERRALS === "off" || v < 18)) continue
    const rs = referralSettings(env)
    const say = t => inLang(t, l).replaceAll("{invitee}", String(rs.invitee)).replaceAll("{referrer}", String(rs.referrer)).replaceAll("{need}", String(VALID_DAYS))
    out.push({
      id: p.id, emoji: p.emoji || "", image: /^https:\/\//.test(p.image || "") ? p.image : "",
      title: say(p.title), text: say(p.text), button: say(p.button), later: say(p.later),
      action: ["trial", "share", "url", "premium", "invite", "close"].includes(p.action) ? p.action : "close",
      url: /^https:\/\//.test(p.url || "") ? p.url : "", share_text: inLang(p.share_text, l),
      days: p.trial?.days || 0, repeat_days: parseInt(p.repeat_days || 0, 10) || 0,
    })
  }
  return json({ popups: out })
}

/** Whether a phone (its hashed install) is in a popup's share: a fixed draw per phone. */
async function inShare(id, inst, share) {
  const d = new Uint8Array(await crypto.subtle.digest("SHA-256", new TextEncoder().encode(`popup:${id}:${inst}`)))
  return d[0] * 100 / 256 < share
}

/** The trial a popup offers, as a TRIAL_CODES entry (null when there is none). */
async function popupTrial(env, id) {
  const p = (await popupList(env)).find(x => String(x.id || "").toUpperCase() === id && x.action === "trial" && x.trial)
  if (!p) return null
  return { days: p.trial.days || 7, tier: p.trial.tier || "premium", max: p.trial.max || 0, until: p.until || "", from: p.from || "", share: p.share ?? null, id: p.id }
}

/** GET: the popups as kept; PUT/POST: replaces them (a JSON list); DELETE: back to the defaults. */
async function adminPopups(req, url, env) {
  const key = url.searchParams.get("key") || req.headers.get("x-admin-key") || ""
  if (!env.ADMIN_KEY || !timingSafeEqual(key, env.ADMIN_KEY)) throw new Problem("not allowed", 403)
  if (req.method === "GET") return json({ popups: await popupList(env), defaults: !(await env.LICENSES.get("popups")) })
  if (req.method === "DELETE") { await env.LICENSES.delete("popups"); return json({ ok: true }) }
  if (req.method !== "PUT" && req.method !== "POST") throw new Problem("method not allowed", 405)
  const list = await req.json().catch(() => null)
  if (!Array.isArray(list)) throw new Problem("a JSON list of popups is expected")
  const ids = new Set()
  for (const p of list) {
    if (!p || !/^[a-z0-9_.-]{1,60}$/i.test(p.id || "")) throw new Problem("each popup needs an id (letters, digits, - _ .)")
    if (ids.has(p.id)) throw new Problem(`two popups have the id ${p.id}`)
    ids.add(p.id)
    if (!inLang(p.title, "en")) throw new Problem(`popup ${p.id}: a title is needed`)
    if (p.action === "trial" && !(p.trial && p.trial.days > 0 && p.trial.days <= 31)) throw new Problem(`popup ${p.id}: "trial": {"days": 1…31} is needed`)
    if (p.action === "share" && !inLang(p.share_text, "en")) throw new Problem(`popup ${p.id}: "share_text" is needed`)
  }
  await env.LICENSES.put("popups", JSON.stringify(list))
  return json({ ok: true, popups: list.length })
}

async function issue(env, key, install, refreshing = false) {
  const raw = key && await env.LICENSES.get(`lic:${key}`)
  if (!raw) throw new Problem("unknown licence key", 404)
  const lic = JSON.parse(raw)
  const until = activeUntil(lic)
  if (!until) throw new Problem("this licence is not active any more", 402)
  // Phones: up to MAX_DEVICES, a new one replacing the one not seen for the longest; at most
  // NEW_DEVICES_PER_MONTH new phones in 30 days (a few reinstalls and replacements, not a shared
  // key going round). Counted in the licence's own Durable Object (seats.js): KV can't hold a
  // limit against phones joining at the same moment.
  const max = Math.max(1, parseInt(env.MAX_DEVICES || "3", 10) || 3)
  const most = parseInt(env.NEW_DEVICES_PER_MONTH || "", 10) || Math.max(6, 2 * max)
  const dev = await hash(install)
  const now = Date.now()
  const seat = await seatsOf(env, key).take(dev, now, max, most, refreshing, { devices: lic.devices, joins: lic.joins })
  if (seat === "replaced") throw new Problem("this phone was replaced by another one; enter the licence key again", 403)
  if (seat === "too many") throw new Problem("this licence took too many new phones this month; write to us if it is yours", 429)
  const exp = Math.floor(Math.min(until, now + TOKEN_DAYS * 86400e3) / 1000)
  const token = await sign(env, { v: 1, k: key.slice(0, 8), p: lic.plan, d: dev, e: exp, i: Math.floor(now / 1000) })
  return json({ token, key, plan: lic.plan, expires: exp })
}

/** Until when (ms) the licence counts; 0 when it doesn't. */
function activeUntil(lic) {
  if (lic.revoked) return 0
  // A free trial without a card: until its end, then nothing (no grace).
  if (lic.until) return lic.until > Date.now() ? lic.until : 0
  if (!lic.subscription) return lic.status === "active" ? Date.now() + 365 * 86400e3 : 0
  if (!["active", "trialing", "past_due"].includes(lic.status)) return 0
  return (lic.periodEnd || 0) * 1000 + GRACE_DAYS * 86400e3
}

// --- Stripe webhooks: renewals, cancellations, refunds ---

function invoiceSub(inv) {
  const s = inv.subscription || inv.parent?.subscription_details?.subscription
  return typeof s === "string" ? s : s?.id || null
}

async function webhook(req, env) {
  const payload = await req.text()
  if (!await verifyStripe(payload, req.headers.get("stripe-signature") || "", env.STRIPE_WEBHOOK || env.STRIPE_WEBHOOKS)) {
    throw new Problem("bad signature", 400)
  }
  const ev = JSON.parse(payload)
  const o = ev.data?.object || {}
  if (String(ev.type || "").startsWith("customer.subscription.")) {
    const key = await env.LICENSES.get(`sub:${o.id}`)
    if (key) {
      // Stripe doesn't promise the order of events: the subscription as it is now, not as the
      // event saw it (an old "active" arriving after "canceled" would bring the licence back).
      const sub = /^sub_[A-Za-z0-9]+$/.test(o.id || "") ? await stripe(env, "GET", `/v1/subscriptions/${o.id}`) : o
      const plan = planOfPrice(env, sub.items?.data?.[0]?.price?.id)
      await update(env, key, lic => { lic.status = sub.status; lic.periodEnd = periodEnd(sub); if (plan) lic.plan = plan })
      if (ev.type === "customer.subscription.deleted") serverPoint(env, "subscription_ended", sub.status || "canceled", plan)
      else if (ev.type === "customer.subscription.updated" && sub.cancel_at_period_end && ev.data?.previous_attributes?.cancel_at_period_end === false) serverPoint(env, "subscription_cancel_asked", "", plan)
    }
  } else if (ev.type === "invoice.paid" && invoiceSub(o)) {
    // Newer API versions name the subscription under parent.subscription_details.
    const id = invoiceSub(o)
    const key = await env.LICENSES.get(`sub:${id}`)
    if (key) {
      const sub = await stripe(env, "GET", `/v1/subscriptions/${id}`)
      await update(env, key, lic => { lic.status = sub.status; lic.periodEnd = periodEnd(sub) })
      // A renewal, or the first payment after a trial (the purchase itself counts at checkout).
      if ((o.amount_paid || 0) > 0 && o.billing_reason === "subscription_cycle") serverPoint(env, "renewal_paid", planOfPrice(env, sub.items?.data?.[0]?.price?.id) || "")
    }
  } else if (ev.type === "charge.refunded" || ev.type === "charge.dispute.created") {
    // A full refund or a chargeback ends the licence it paid for, and its subscription with it
    // (a partial refund, such as a goodwill gesture, leaves both alone).
    const dispute = ev.type === "charge.dispute.created"
    const charge = dispute ? await stripe(env, "GET", `/v1/charges/${o.charge}`) : o
    const full = dispute || charge.refunded || (charge.amount_refunded || 0) >= (charge.amount || 1)
    if (!full) return json({ ok: true })
    serverPoint(env, "refund", dispute ? "dispute" : "refund")
    const keys = new Set()
    // A subscription payment: charge → invoice → subscription.
    let invoice = typeof charge.invoice === "string" ? charge.invoice : charge.invoice?.id
    if (!invoice && charge.payment_intent) {
      const ip = await stripe(env, "GET", `/v1/invoice_payments?payment[type]=payment_intent&payment[payment_intent]=${charge.payment_intent}`).catch(() => null)
      invoice = ip?.data?.[0]?.invoice
      if (invoice && typeof invoice !== "string") invoice = invoice.id
    }
    if (invoice) {
      const inv = await stripe(env, "GET", `/v1/invoices/${invoice}`)
      const sub = invoiceSub(inv)
      const key = sub && await env.LICENSES.get(`sub:${sub}`)
      if (key) {
        keys.add(key)
        await stripe(env, "DELETE", `/v1/subscriptions/${sub}`).catch(() => null)
      }
    }
    // A one-time payment: its checkout session.
    if (charge.payment_intent) {
      const sessions = await stripe(env, "GET", `/v1/checkout/sessions?payment_intent=${charge.payment_intent}`)
      for (const s of sessions.data || []) {
        const key = await env.LICENSES.get(`session:${s.id}`)
        if (key) keys.add(key)
      }
    }
    for (const key of keys) await update(env, key, lic => { lic.revoked = true })
  }
  return json({ ok: true })
}

async function update(env, key, change) {
  const raw = await env.LICENSES.get(`lic:${key}`)
  if (!raw) return
  const lic = JSON.parse(raw)
  change(lic)
  await env.LICENSES.put(`lic:${key}`, JSON.stringify(lic))
}

function periodEnd(sub) {
  // Newer API versions keep the period on the subscription's items.
  return sub.current_period_end || sub.items?.data?.[0]?.current_period_end || null
}

async function verifyStripe(payload, header, secret) {
  const parts = Object.fromEntries(header.split(",").map(kv => kv.split("=", 2)))
  const t = parts.t
  if (!t || !secret || Math.abs(Date.now() / 1000 - Number(t)) > 300) return false
  const k = await crypto.subtle.importKey("raw", new TextEncoder().encode(secret), { name: "HMAC", hash: "SHA-256" }, false, ["sign"])
  const mac = hex(await crypto.subtle.sign("HMAC", k, new TextEncoder().encode(`${t}.${payload}`)))
  return header.split(",").some(kv => kv.startsWith("v1=") && timingSafeEqual(kv.slice(3), mac))
}

// --- Helpers ---

async function stripe(env, method, path, form) {
  const r = await fetch(`${env.STRIPE_API || "https://api.stripe.com"}${path}`, {
    method,
    headers: { authorization: `Bearer ${env.STRIPE_SECRET}`, "content-type": "application/x-www-form-urlencoded" },
    body: form ? new URLSearchParams(form) : undefined,
  })
  const j = await r.json().catch(() => ({}))
  if (!r.ok) {
    // Stripe's own words stay in the log: they can name objects and the key's last digits.
    console.log("stripe", method, path.split("?")[0], r.status, j.error?.code || "", j.error?.message || "")
    throw new Problem("the payment provider refused the request, try again later", 502)
  }
  return j
}

/** A licence token: base64url(JSON payload) "." base64url(Ed25519 signature of the payload part). */
async function sign(env, payload) {
  const key = await crypto.subtle.importKey("pkcs8", b64decode(env.SIGNING_KEY), { name: "Ed25519" }, false, ["sign"])
  const body = b64url(new TextEncoder().encode(JSON.stringify(payload)))
  const sig = await crypto.subtle.sign({ name: "Ed25519" }, key, new TextEncoder().encode(body))
  return `${body}.${b64url(new Uint8Array(sig))}`
}

/** The device field: never the raw install ID, so a token says nothing about the phone. */
async function hash(install) {
  const d = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(`omnichat-device:${install}`))
  return b64url(new Uint8Array(d)).slice(0, 22)
}

// Every plan a paid checkout may carry. Lifetime plans are not sold any more (SALE_RE), but a
// lifetime payment made before still turns into its licence, and lifetime licences keep working.
const PLAN_RE = /^(plus|premium|privacy)_(monthly|yearly|lifetime)$/

/** A paid session's licence key: derived from the session with a secret, so it is the same
 *  however many requests create it at once. Same form as newKey(). */
async function sessionKey(env, session) {
  const raw = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(`mosaik-licence-key:${env.SIGNING_KEY || ""}`))
  const k = await crypto.subtle.importKey("raw", raw, { name: "HMAC", hash: "SHA-256" }, false, ["sign"])
  const mac = new Uint8Array(await crypto.subtle.sign("HMAC", k, new TextEncoder().encode(session)))
  const a = "ABCDEFGHJKLMNPQRSTUVWXYZ23456789"
  return Array.from(mac.slice(0, 20), b => a[b % a.length]).join("").match(/.{5}/g).join("-")
}

function newKey() {
  // 20 characters, no look-alikes, grouped for reading: XXXXX-XXXXX-XXXXX-XXXXX.
  const a = "ABCDEFGHJKLMNPQRSTUVWXYZ23456789"
  const r = crypto.getRandomValues(new Uint8Array(20))
  const s = Array.from(r, b => a[b % a.length]).join("")
  return s.match(/.{5}/g).join("-")
}

function normKey(k) {
  const s = String(k || "").toUpperCase().replace(/[^A-Z0-9]/g, "")
  if (s.length !== 20) throw new Problem("a licence key has 20 letters and digits", 400)
  return s.match(/.{5}/g).join("-")
}

function checkInstall(install) {
  if (!/^[a-f0-9]{32}$/.test(install || "")) throw new Problem("bad install id")
}

// ---- Messages to one phone ----
//
// A reply to a report or an idea, written in the dashboard (or tools/messages.mjs) and shown by
// the app as a popup: the app already asks /popups every 6 hours with its install ID, from which
// the reference its reports and ideas carry is computed (premium.rs report_id). So it reaches
// the versions already installed. Kept under "msg:<reference>" (MESSAGE_DAYS), at most
// MESSAGES_KEPT per phone; "forget" deletes them with the reports. Text only, with at most one
// link to a site of ours (MESSAGE_HOSTS), never another address.

const MESSAGE_DAYS = 180
const MESSAGES_KEPT = 10
const MESSAGE_MAX = 600 // characters: the popup doesn't scroll in the versions already installed
const MESSAGE_HOSTS = ["github.com", "discord.gg", "discord.com", "mosaik.chat"]
const MESSAGE_TITLE = {
  en: "A message from Mosaik", fr: "Un message de Mosaik", de: "Eine Nachricht von Mosaik",
  es: "Un mensaje de Mosaik", it: "Un messaggio da Mosaik", pt: "Uma mensagem do Mosaik",
}
const MESSAGE_LINK = { en: "Open", fr: "Ouvrir", de: "Öffnen", es: "Abrir", it: "Apri", pt: "Abrir" }
const MESSAGE_LATER = { en: "Close", fr: "Fermer", de: "Schließen", es: "Cerrar", it: "Chiudi", pt: "Fechar" }

/** The reference a phone's reports and ideas carry (premium.rs report_id), from its install ID. */
async function reportIdOf(install) {
  const d = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(`mosaik-report:${install}`))
  return b64url(new Uint8Array(d)).slice(0, 22)
}

/** A link a message may carry: https, on a site of ours (this Worker's own addresses too). */
function messageLinkOk(env, link) {
  let u
  try { u = new URL(link) } catch { return false }
  if (u.protocol !== "https:" || u.username || u.password) return false
  const own = [env.ORIGIN, ...originsOf(env)].map(o => { try { return new URL(o).host } catch { return "" } }).filter(Boolean)
  return own.includes(u.host) || MESSAGE_HOSTS.some(h => u.hostname === h || u.hostname.endsWith(`.${h}`))
}

/** A phone's messages, as the app's popups (oldest first). The first time each goes out, it is
 *  marked delivered: the dashboard can say the phone got it. */
async function messagePopups(env, install, lang) {
  const rid = await reportIdOf(install)
  const box = await env.LICENSES.get(`msg:${rid}`, "json").catch(() => null)
  const list = Array.isArray(box?.messages) ? box.messages : []
  if (!list.length) return []
  const now = new Date().toISOString()
  let changed = false
  const out = list.map(m => {
    if (!m.delivered) { m.delivered = now; changed = true }
    const link = m.url && messageLinkOk(env, m.url) ? m.url : ""
    return {
      id: `msg-${m.id}`, emoji: "💬", image: "", title: m.title || inLang(MESSAGE_TITLE, lang), text: m.text,
      button: link ? inLang(MESSAGE_LINK, lang) : "", later: link ? inLang(MESSAGE_LATER, lang) : "",
      action: link ? "url" : "close", url: link, share_text: "", days: 0, repeat_days: 0,
    }
  })
  if (changed) await env.LICENSES.put(`msg:${rid}`, JSON.stringify({ messages: list }), { expirationTtl: MESSAGE_DAYS * 86400 })
  return out
}

/** GET ?to=<reference>: a phone's messages; POST {to, text, title?, url?}: writes one;
 *  DELETE ?to=<reference>[&id=…]: removes one, or all of that phone's. */
async function adminMessages(req, url, env) {
  const key = req.headers.get("x-admin-key") || url.searchParams.get("key") || ""
  if (!env.ADMIN_KEY || !timingSafeEqual(key, env.ADMIN_KEY)) throw new Problem("not allowed", 403)
  const input = req.method === "POST" ? await body(req, 16 * 1024) : {}
  const to = String(input.to || url.searchParams.get("to") || "")
  if (!/^[A-Za-z0-9_-]{22}$/.test(to)) throw new Problem("to: the reference of a report or an idea (22 characters)")
  const name = `msg:${to}`
  const box = await env.LICENSES.get(name, "json").catch(() => null)
  let list = Array.isArray(box?.messages) ? box.messages : []
  if (req.method === "GET") return json({ to, messages: list })
  if (req.method === "DELETE") {
    const id = url.searchParams.get("id")
    list = id ? list.filter(m => m.id !== id) : []
    if (list.length) await env.LICENSES.put(name, JSON.stringify({ messages: list }), { expirationTtl: MESSAGE_DAYS * 86400 })
    else await env.LICENSES.delete(name)
    return json({ ok: true, messages: list })
  }
  if (req.method !== "POST") throw new Problem("method not allowed", 405)
  const clean = (v, max) => String(v || "").replace(/[\u0000-\u0008\u000b-\u001f\u007f]/g, "").trim().slice(0, max)
  const text = clean(input.text, MESSAGE_MAX + 1)
  if (!text) throw new Problem("the message is empty")
  if (text.length > MESSAGE_MAX) throw new Problem(`the message is too long (${MESSAGE_MAX} characters at most)`)
  const link = clean(input.url, 300)
  if (link && !messageLinkOk(env, link)) throw new Problem(`the link must be https, on ${MESSAGE_HOSTS.join(", ")} or this server`)
  const m = { id: shortId(), at: new Date().toISOString(), text, ...(clean(input.title, 60) ? { title: clean(input.title, 60) } : {}), ...(link ? { url: link } : {}) }
  list = [...list, m].slice(-MESSAGES_KEPT)
  await env.LICENSES.put(name, JSON.stringify({ messages: list }), { expirationTtl: MESSAGE_DAYS * 86400 })
  serverPoint(env, "admin_message", "")
  return json({ ok: true, message: m })
}

// ---- Problem reports and network suggestions (sent from the app's settings) ----
//
// Kept in the same KV namespace, under "report:" and "suggest:" (reports for 90 days). Read them
// at /admin?key=<ADMIN_KEY> (secret: `wrangler secret put ADMIN_KEY`) or in Cloudflare's KV page.

const REPORT_MAX = 400_000 // characters: the text and its logs
const REPORT_BODY_MAX = 2 * 1024 * 1024 // bytes of the request (UTF-8, JSON escapes)
const REPORTS_PER_DAY = 5 // per phone
const SUGGESTIONS_PER_DAY = 10 // per phone

/** Counts a phone's sends of one kind today, and the connection's; refuses past either limit.
 *  The counters live in the Referrals object (referral.js: allow), not in KV. */
async function rateLimit(env, req, kind, install, max, perAddress) {
  const now = helpers(env).now(req)
  const from = await addressKey(env, req, now)
  if (!await allow(env, `${kind}:ip:${from}`, perAddress, now) || !await allow(env, `${kind}:${install || "unknown"}`, max, now)) {
    throw new Problem("too many sends today, try again tomorrow", 429)
  }
}

/** A daily limit per connection on calls that reach Stripe. It fails open: when the counters
 *  can't be reached, a buyer is never refused for it. */
async function stripeBudget(env, req, kind, max) {
  const now = helpers(env).now(req)
  let ok = true
  try { ok = await allow(env, `${kind}:ip:${await addressKey(env, req, now)}`, max, now) } catch (e) { console.log("limits unavailable", e && e.message) }
  if (!ok) throw new Problem("too many attempts from this connection today, try again tomorrow", 429)
}

function limitOf(env, name, dflt) {
  const n = parseInt(env[name] || "", 10)
  return Number.isFinite(n) && n > 0 ? n : dflt
}

function shortId() {
  const b = new Uint8Array(6)
  crypto.getRandomValues(b)
  return Array.from(b, x => "ABCDEFGHJKLMNPQRSTUVWXYZ23456789"[x % 32]).join("")
}

/** A count the Worker itself knows better than the phones (a payment, a trial, a report):
 *  one Analytics Engine point, same columns as the app's (name, prop, version, locale, plan,
 *  sdk), with no ID of anyone. The dashboard reads them with the rest. */
function serverPoint(env, name, prop = "", plan = "", version = "server") {
  if (!env.ANALYTICS) return
  const clean = (v, max) => String(v || "").toLowerCase().replace(/[^a-z0-9_.:-]/g, "").slice(0, max)
  try {
    env.ANALYTICS.writeDataPoint({ indexes: [name], blobs: [name, clean(prop, 40), clean(version, 24) || "server", "unknown", clean(plan, 20), ""], doubles: [1] })
  } catch {}
}

/** A problem report: what the person wrote, the app's recent logs (made anonymous on the phone). */
async function report(req, env) {
  const b = await body(req, REPORT_BODY_MAX)
  const text = String(b.text || "").slice(0, 5000)
  const log = String(b.log || "")
  if (!text.trim() && !log.trim()) throw new Problem("empty report")
  if (text.length + log.length > REPORT_MAX) throw new Problem("report too large", 413)
  const install = String(b.install || "").slice(0, 64)
  await rateLimit(env, req, "report", install, REPORTS_PER_DAY, limitOf(env, "REPORTS_PER_IP", 20))
  const id = shortId()
  const at = new Date().toISOString()
  const meta = { at, version: String(b.version || "").slice(0, 40), device: String(b.device || "").slice(0, 120), networks: String(b.networks || "").slice(0, 200), plan: String(b.plan || "").slice(0, 20) }
  await env.LICENSES.put(`report:${at}:${id}`, JSON.stringify({ id, install, text, log, ...meta }), { expirationTtl: 90 * 86400, metadata: { id, install, ...meta, text: text.slice(0, 120) } })
  // Reports by network and version, in the dashboard beside the rest.
  const nets = meta.networks.split(",").map(n => n.trim().split(" ")[0]).filter(Boolean)
  for (const n of nets.length ? nets.slice(0, 12) : ["none"]) serverPoint(env, "bug_report", n, meta.plan, meta.version.split(" ")[0])
  return json({ id })
}

/** An idea from the app: a network to add (`kind` "network", the default) or a feature
 *  ("feature", its text in `network`, kept for older apps). Extra Privacy sends no `install`:
 *  such a suggestion is then limited per connection for the day, through a hash that changes
 *  every day and is forgotten after two, so nothing ties it to a phone. */
async function suggest(req, env) {
  const b = await body(req)
  const kind = b.kind === "feature" ? "feature" : "network"
  const text = String(b.network || "").trim().slice(0, kind === "feature" ? 300 : 60)
  if (!text) throw new Problem(kind === "feature" ? "what would you like?" : "which network?")
  const install = String(b.install || "").slice(0, 64)
  await rateLimit(env, req, "suggest", install || await anonymousSender(req), SUGGESTIONS_PER_DAY, limitOf(env, "SUGGESTIONS_PER_IP", 30))
  const at = new Date().toISOString()
  const note = String(b.note || "").slice(0, 1000)
  const entry = { kind, network: text, note, at, ...(install ? { install } : {}) }
  await env.LICENSES.put(`suggest:${at}:${shortId()}`, JSON.stringify(entry), { expirationTtl: 2 * 365 * 86400, metadata: { kind, network: text.slice(0, 120), ...(install ? { install } : {}), note: note.slice(0, 120) } })
  // A tally per network, so the most wanted show at a glance.
  if (kind === "network") {
    const tally = `suggest-count:${text.toLowerCase()}`
    await env.LICENSES.put(tally, String(parseInt(await env.LICENSES.get(tally) || "0", 10) + 1))
  }
  await postIdea(env, kind, text, note)
  return json({ ok: true })
}

/** The idea in the team's Discord channel: what was asked, nothing about who asked (no phone
 *  reference, no address). Mentions are switched off so a text can't ping anyone. A Discord
 *  failure doesn't fail the suggestion, which is kept here anyway. */
async function postIdea(env, kind, text, note) {
  if (!env.DISCORD_IDEAS_WEBHOOK) return
  const embed = {
    title: kind === "feature" ? "💡 Feature idea" : "🌐 Network request",
    description: text.slice(0, 2000),
    color: kind === "feature" ? 0x6C5CE7 : 0x00C2FF,
    timestamp: new Date().toISOString(),
    ...(note ? { fields: [{ name: "Note", value: note.slice(0, 1000) }] } : {}),
  }
  try {
    await fetch(env.DISCORD_IDEAS_WEBHOOK, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ embeds: [embed], allowed_mentions: { parse: [] } }),
    })
  } catch (e) {}
}

/** A day's stand-in for a sender without a phone reference: the connection's address, hashed
 *  with the day (so two days can't be linked), only to count its sends. */
async function anonymousSender(req) {
  const ip = req.headers.get("cf-connecting-ip") || "unknown"
  const day = new Date().toISOString().slice(0, 10)
  const sum = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(`mosaik-anon:${day}:${ip}`))
  return "anon-" + Array.from(new Uint8Array(sum).slice(0, 9), x => x.toString(16).padStart(2, "0")).join("")
}

/** Extra Privacy: deletes every report and suggestion sent from this phone. The counts of use
 *  (/events) hold nothing that tells one phone from another, so there is nothing of it in them. */
async function forget(req, env) {
  const b = await body(req)
  const install = String(b.install || "")
  if (!/^[A-Za-z0-9_-]{22}$/.test(install)) throw new Problem("bad id")
  await rateLimit(env, req, "forget", install, 5, 10)
  let deleted = 0
  for (const prefix of ["report:", "suggest:"]) {
    let cursor
    do {
      const page = await env.LICENSES.list({ prefix, cursor, limit: 1000 })
      for (const k of page.keys) {
        // Entries from before this had no sender in their listing: read them.
        const from = k.metadata?.install ?? (await env.LICENSES.get(k.name, "json"))?.install
        if (from !== install) continue
        await env.LICENSES.delete(k.name)
        deleted++
      }
      cursor = page.list_complete ? undefined : page.cursor
    } while (cursor)
  }
  // And the messages written to this phone.
  if (await env.LICENSES.get(`msg:${install}`)) { await env.LICENSES.delete(`msg:${install}`); deleted++ }
  return json({ deleted })
}

/** Reports (newest first, without their logs), suggestion tallies, and product analytics.
 *  Pass `?format=html` for a live dark-mode dashboard, or `?days=30` to adjust the window. */
async function admin(req, url, env) {
  // The header keeps the key out of addresses (browser history, logs); ?key= still works.
  const key = req.headers.get("x-admin-key") || url.searchParams.get("key") || ""
  if (!env.ADMIN_KEY || !timingSafeEqual(key, env.ADMIN_KEY)) throw new Problem("not allowed", 403)
  const one = url.searchParams.get("report")
  if (one) {
    // Reports and suggestions only, never a licence (its e-mail) or another key.
    if (!/^(report|suggest):/.test(one)) throw new Problem("no such report", 404)
    const v = await env.LICENSES.get(one)
    if (!v) throw new Problem("no such report", 404)
    return new Response(v, { headers: { "content-type": "application/json; charset=utf-8" } })
  }
  const days = Math.min(90, Math.max(1, parseInt(url.searchParams.get("days") || "30", 10) || 30))
  const reports = (await env.LICENSES.list({ prefix: "report:", limit: 200 })).keys.map(k => ({ key: k.name, ...k.metadata })).reverse()
  const counts = {}
  for (const k of (await env.LICENSES.list({ prefix: "suggest-count:", limit: 500 })).keys) counts[k.name.slice(14)] = parseInt(await env.LICENSES.get(k.name) || "0", 10)
  const suggestions = (await env.LICENSES.list({ prefix: "suggest:", limit: 200 })).keys.map(k => ({ at: k.name.slice(8, 32), ...k.metadata })).reverse()
  const analytics = await loadAnalytics(env, days)
  const referrals = await referralStats(env, Date.now()).catch(e => ({ error: String(e && e.message || e) }))
  if (url.searchParams.get("format") === "html") return analyticsDashboardHtml(analytics, counts, reports, suggestions, referrals)
  return json({ analytics, reports, suggestionCounts: counts, suggestions, referrals })
}

// ---- Privacy-first product analytics (stored in LICENSES KV, 90-day retention) ----
//
// Accepts anonymous batched events from the app (`POST /events`) to understand which networks,
// features, and offer funnels matter most — zero PII, zero message content, zero contacts.

const EVENTS_MAX_BATCH = 60
/** Kinds of event (name and property) in one batch of the summed format. */
const EVENTS_MAX_KINDS = 200
const ALLOWED_EVENT_RE = /^[a-z0-9_.:-]{1,48}$/

function cleanKey(s, max = 40) {
  return String(s || "").toLowerCase().replace(/[^a-z0-9_.:-]/g, "").slice(0, max)
}

function inc(map, k, by = 1) {
  if (!k) return
  map[k] = (map[k] || 0) + by
}

/** The counts of a batch, by event and property: the app's new format ("counts": [{name, prop,
 *  n}], already summed on the phone) and the old one ("events": [{name, prop}], one per event). */
function batchCounts(b) {
  const out = new Map()
  const add = (name, prop, n) => {
    name = cleanKey(name, 48)
    if (!ALLOWED_EVENT_RE.test(name)) return
    n = Math.min(100000, Math.max(0, Math.floor(Number(n) || 0)))
    if (!n) return
    const k = `${name}\u0000${cleanKey(prop, 40)}`
    out.set(k, (out.get(k) || 0) + n)
  }
  if (Array.isArray(b.counts)) for (const c of b.counts.slice(0, EVENTS_MAX_KINDS)) if (c && typeof c === "object") add(c.name, c.prop, c.n)
  if (Array.isArray(b.events)) for (const ev of b.events.slice(0, EVENTS_MAX_BATCH)) if (ev && typeof ev === "object") add(ev.name, ev.prop, 1)
  return [...out].map(([k, n]) => { const [name, prop] = k.split("\u0000"); return { name, prop, n } })
}

async function ingestEvents(req, env) {
  const b = await body(req)
  // No phone or install ID: older apps still send one, and it is ignored. Against floods, the
  // optional EVENTS_LIMIT rate limit binding counts by address for a minute and stores nothing.
  if (env.EVENTS_LIMIT) {
    const { success } = await env.EVENTS_LIMIT.limit({ key: req.headers.get("cf-connecting-ip") || "unknown" })
    if (!success) throw new Problem("too many sends, try again later", 429)
  }
  const counts = batchCounts(b)
  const first = b.first === true
  if (!counts.length && !first) return json({ ok: true, accepted: 0 })
  const version = cleanKey(b.version, 24) || "unknown"
  const locale = cleanKey(b.locale, 12) || "unknown"
  const plan = cleanKey(b.plan, 20) || "free"
  const sdk = cleanKey(b.sdk, 4)
  const accepted = counts.reduce((a, c) => a + c.n, 0)

  // Workers Analytics Engine (binding ANALYTICS): one data point per kind of event in the
  // batch, written without waiting and outside KV (free plan: 100,000 points a day, against
  // KV's 1,000 writes). Nothing ties a point to a phone.
  if (env.ANALYTICS) {
    const ctx = [version, locale, plan, sdk]
    for (const c of counts) env.ANALYTICS.writeDataPoint({ indexes: [c.name], blobs: [c.name, c.prop, ...ctx], doubles: [c.n] })
    if (first) env.ANALYTICS.writeDataPoint({ indexes: ["dau"], blobs: ["dau", "", ...ctx], doubles: [1] })
    return json({ ok: true, accepted })
  }

  // Without it: the day's totals in one KV key (a write per batch: only for small numbers).
  const day = new Date().toISOString().slice(0, 10)
  const dayKey = `an:day:${day}`
  const agg = JSON.parse((await env.LICENSES.get(dayKey)) || "null") || emptyDay(day)
  if (first) addDau(agg, version, locale, plan, sdk, 1)
  for (const c of counts) addCount(agg, c.name, c.prop, c.n)
  await env.LICENSES.put(dayKey, JSON.stringify(agg), { expirationTtl: 95 * 86400 })
  return json({ ok: true, accepted })
}

/** The web page's anonymous counts (POST /site, sent with sendBeacon): a visit or a download
 *  button pressed, with where the visitor came from ("reddit", an ad's campaign tag), the page,
 *  the system and the language. No cookie, no identifier, nothing about the visitor is kept
 *  (EVENTS_LIMIT counts by address for a minute only, against floods). Analytics Engine only. */
const SITE_EVENTS = new Set(["visit", "download"])
async function siteEvent(req, env) {
  const b = await body(req, 2048)
  const kind = cleanKey(b.e, 12)
  if (!SITE_EVENTS.has(kind)) throw new Problem("unknown event", 400)
  if (env.EVENTS_LIMIT) {
    const { success } = await env.EVENTS_LIMIT.limit({ key: req.headers.get("cf-connecting-ip") || "unknown" })
    if (!success) throw new Problem("too many sends, try again later", 429)
  }
  const src = cleanKey(b.src, 24) || "direct"
  const campaign = cleanKey(b.c, 15)
  const page = cleanKey(b.p, 24) || "home"
  const os = cleanKey(b.os, 10) || "unknown"
  const lang = cleanKey(b.lang, 12) || "unknown"
  if (env.ANALYTICS) {
    try {
      env.ANALYTICS.writeDataPoint({ indexes: [`site_${kind}`], blobs: [`site_${kind}`, campaign ? `${src}:${campaign}` : src, "site", lang, page, os], doubles: [1] })
    } catch {}
  }
  return new Response(null, { status: 204, headers: { "access-control-allow-origin": "*" } })
}

function emptyDay(day) {
  return { day, dau: 0, events: {}, features: {}, networks: {}, tabs: {}, upsellShown: {}, upsellClicked: {}, plans: {}, versions: {}, locales: {}, sdks: {}, funnel: {} }
}

function addDau(agg, version, locale, plan, sdk, n) {
  agg.dau = (agg.dau || 0) + n
  inc(agg.versions, version, n)
  inc(agg.locales, locale, n)
  inc(agg.plans, plan, n)
  if (sdk) { agg.sdks = agg.sdks || {}; inc(agg.sdks, sdk, n) }
}

function addCount(agg, name, prop, n) {
  inc(agg.events, name, n)
  switch (name) {
    case "feature_used": inc(agg.features, prop, n); break
    case "network_connected": inc(agg.networks, prop, n); break
    case "tab_view": inc(agg.tabs, prop, n); break
    case "upsell_shown": inc(agg.upsellShown, prop, n); inc(agg.funnel, "upsell_shown", n); break
    case "upsell_clicked": inc(agg.upsellClicked, prop, n); inc(agg.funnel, "upsell_clicked", n); break
    case "paywall_opened": inc(agg.funnel, "paywall_opened", n); if (prop) inc(agg.funnel, `paywall_from:${prop}`, n); break
    case "checkout_started": inc(agg.funnel, "checkout_started", n); if (prop) inc(agg.funnel, `checkout:${prop}`, n); break
    case "trial_started": inc(agg.funnel, "trial_started", n); break
    case "purchase_completed": inc(agg.funnel, "purchase_completed", n); break
  }
}

/** The days Analytics Engine holds, through its SQL API (secrets CF_ACCOUNT_ID and AE_TOKEN,
 *  a token with "Account Analytics: Read"). One query per dashboard view. */
async function analyticsEngineDays(env, days) {
  if (!env.CF_ACCOUNT_ID || !env.AE_TOKEN) return null
  const dataset = env.AE_DATASET || "mosaik_events"
  const sql = `SELECT toDate(timestamp) AS day, blob1 AS name, blob2 AS prop, blob3 AS version, blob4 AS locale, blob5 AS plan, blob6 AS sdk,
    SUM(_sample_interval * double1) AS n FROM ${dataset} WHERE timestamp > NOW() - INTERVAL '${days}' DAY
    GROUP BY day, name, prop, version, locale, plan, sdk FORMAT JSON`
  const r = await fetch(`https://api.cloudflare.com/client/v4/accounts/${env.CF_ACCOUNT_ID}/analytics_engine/sql`, {
    method: "POST", headers: { authorization: `Bearer ${env.AE_TOKEN}` }, body: sql,
  })
  if (!r.ok) return null
  const out = {}
  for (const row of (await r.json()).data || []) {
    const day = String(row.day).slice(0, 10)
    const agg = out[day] || (out[day] = emptyDay(day))
    const n = Math.round(Number(row.n) || 0)
    if (row.name === "dau") addDau(agg, row.version, row.locale, row.plan, row.sdk, n)
    else addCount(agg, row.name, row.prop, n)
  }
  return out
}

async function loadAnalytics(env, days) {
  const daily = []
  const totals = {
    days, totalDauSum: 0, events: {}, features: {}, networks: {}, tabs: {},
    upsellShown: {}, upsellClicked: {}, plans: {}, versions: {}, locales: {}, sdks: {}, funnel: {},
  }
  const engine = await analyticsEngineDays(env, days).catch(() => null)
  const now = Date.now()
  for (let i = days - 1; i >= 0; i--) {
    const day = new Date(now - i * 86400e3).toISOString().slice(0, 10)
    // A day can have both: KV totals from before the switch, Analytics Engine's after.
    const parts = []
    const raw = await env.LICENSES.get(`an:day:${day}`)
    if (raw) parts.push(JSON.parse(raw))
    if (engine?.[day]) parts.push(engine[day])
    if (!parts.length) continue
    let dau = 0, events = 0
    for (const d of parts) {
      dau += d.dau || 0
      events += Object.values(d.events || {}).reduce((a, b) => a + b, 0)
      for (const k of ["events", "features", "networks", "tabs", "upsellShown", "upsellClicked", "plans", "versions", "locales", "sdks", "funnel"]) {
        for (const [ek, ev] of Object.entries(d[k] || {})) inc(totals[k], ek, ev)
      }
    }
    daily.push({ day, dau, events })
    totals.totalDauSum += dau
  }
  return { totals, daily }
}

function analyticsDashboardHtml(analytics, suggestionCounts, reports, suggestions = [], referrals = null) {
  const esc = s => String(s).replace(/[&<>"]/g, c => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" })[c])
  const rows = obj => Object.entries(obj || {}).sort((a, b) => b[1] - a[1]).slice(0, 20)
    .map(([k, v]) => `<tr><td>${esc(k)}</td><td class="n">${v}</td></tr>`).join("") || `<tr><td colspan="2" class="dim">Aucune donnée</td></tr>`
  const t = analytics.totals
  const daysRows = analytics.daily.slice(-14).reverse()
    .map(d => `<tr><td>${esc(d.day)}</td><td class="n">${d.dau}</td><td class="n">${d.events}</td></tr>`).join("") || `<tr><td colspan="3" class="dim">Aucune donnée</td></tr>`
  // "Répondre": a message to the phone that sent it (none for an idea sent without a reference).
  const replyTo = install => /^[A-Za-z0-9_-]{22}$/.test(install || "") ? `<br><button class="reply" data-to="${esc(install)}">Répondre</button>` : ""
  const ideaRows = suggestions.filter(x => x.kind === "feature").slice(0, 30)
    .map(x => `<tr><td class="dim">${esc(String(x.at || "").slice(0, 10))}</td><td>${esc(x.network)}${x.note ? `<br><span class="dim">${esc(x.note)}</span>` : ""}${replyTo(x.install)}</td></tr>`).join("") || `<tr><td colspan="2" class="dim">Aucune idée</td></tr>`
  const reportRows = reports.slice(0, 30)
    .map(x => `<tr><td class="dim">${esc(String(x.at || "").slice(0, 10))}<br>${esc(String(x.version || "").split(" ")[0])}</td><td>${esc(x.text || "")}${x.networks ? `<br><span class="dim">${esc(x.networks)}</span>` : ""}${replyTo(x.install)}</td></tr>`).join("") || `<tr><td colspan="2" class="dim">Aucun rapport</td></tr>`
  const html = `<!doctype html><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>Mosaik Analytics</title>
<style>
  body{font:15px system-ui,sans-serif;background:#0b0b10;color:#ececf4;max-width:1040px;margin:24px auto;padding:0 16px}
  h1{font-size:24px;margin:0 0 6px} .sub{color:#8e8ea3;margin-bottom:20px}
  .grid{display:grid;grid-template-columns:repeat(auto-fit,minmax(280px,1fr));gap:14px}
  .card{background:#14141d;border:1px solid #242434;border-radius:14px;padding:14px}
  h2{font-size:15px;margin:0 0 10px;color:#a99bff;text-transform:uppercase;letter-spacing:.5px}
  table{width:100%;border-collapse:collapse} td,th{padding:5px 4px;border-bottom:1px solid #1e1e2c;text-align:left}
  .n{text-align:right;font-variant-numeric:tabular-nums;font-weight:600} .dim{color:#777}
  button{font:inherit;background:#2a2550;color:#d8d0ff;border:1px solid #3d3670;border-radius:8px;padding:3px 10px;margin-top:6px;cursor:pointer}
  dialog{background:#14141d;color:#ececf4;border:1px solid #3d3670;border-radius:14px;width:min(520px,92vw)}
  dialog textarea,dialog input{width:100%;box-sizing:border-box;background:#0b0b10;color:#ececf4;border:1px solid #242434;border-radius:8px;padding:8px;font:inherit}
  .wide{grid-column:1/-1}
</style>
<h1>Mosaik Analytics</h1>
<div class="sub">Fenêtre : ${t.days} jours · Somme DAU : <b>${t.totalDauSum}</b> · Rapports récents : <b>${reports.length}</b></div>
<div class="grid">
  <div class="card"><h2>Entonnoir Offre (Funnel)</h2><table>${rows(t.funnel)}</table></div>
  <div class="card"><h2>Fonctionnalités utilisées</h2><table>${rows(t.features)}</table></div>
  <div class="card"><h2>Réseaux connectés / actifs</h2><table>${rows(t.networks)}</table></div>
  <div class="card"><h2>Onglets consultés</h2><table>${rows(t.tabs)}</table></div>
  <div class="card"><h2>Upsells affichés</h2><table>${rows(t.upsellShown)}</table></div>
  <div class="card"><h2>Upsells cliqués</h2><table>${rows(t.upsellClicked)}</table></div>
  <div class="card"><h2>Offres / Plans (DAU)</h2><table>${rows(t.plans)}</table></div>
  <div class="card"><h2>Versions / Langues</h2><table>${rows(t.versions)}</table><br><table>${rows(t.locales)}</table><br><table>${rows(t.sdks)}</table></div>
  <div class="card"><h2>Réseaux demandés</h2><table>${rows(suggestionCounts)}</table></div>
  <div class="card"><h2>Idées de fonctionnalités</h2><table>${ideaRows}</table></div>
  <div class="card wide"><h2>Rapports récents</h2><table>${reportRows}</table></div>
  <div class="card"><h2>14 derniers jours</h2><table><tr><th>Jour</th><th class="n">DAU</th><th class="n">Events</th></tr>${daysRows}</table></div>
</div>${referralHtml(referrals, esc)}
<dialog id="msg"><form method="dialog" id="msgform">
  <h2>Message à ce téléphone</h2>
  <p class="dim">Affiché une fois dans l'app, en popup (au plus 6 h après, à l'ouverture). Texte seulement, ${MESSAGE_MAX} caractères au plus.</p>
  <textarea id="msgtext" rows="6" maxlength="${MESSAGE_MAX}" required></textarea>
  <p><input id="msgurl" placeholder="Lien facultatif : https sur ${MESSAGE_HOSTS.join(", ")}"></p>
  <p id="msgstate" class="dim"></p>
  <button value="cancel" formnovalidate>Annuler</button> <button id="msgsend" value="send">Envoyer</button>
</form></dialog>
<script>
(() => {
  const dlg = document.getElementById("msg"), state = document.getElementById("msgstate")
  let to = "", btn = null
  const key = () => {
    let k = new URLSearchParams(location.search).get("key") || sessionStorage.getItem("mosaik-admin") || ""
    if (!k) k = prompt("Clé admin") || ""
    if (k) sessionStorage.setItem("mosaik-admin", k)
    return k
  }
  document.querySelectorAll("button.reply").forEach(b => b.addEventListener("click", () => {
    to = b.dataset.to; btn = b; state.textContent = ""; dlg.showModal()
  }))
  document.getElementById("msgsend").addEventListener("click", async e => {
    e.preventDefault()
    const text = document.getElementById("msgtext").value.trim()
    if (!text) return
    const k = key()
    if (!k) return
    state.textContent = "Envoi…"
    const r = await fetch("/admin/messages", { method: "POST", headers: { "x-admin-key": k, "content-type": "application/json" },
      body: JSON.stringify({ to, text, url: document.getElementById("msgurl").value.trim() }) })
    const j = await r.json().catch(() => ({}))
    if (!r.ok) { state.textContent = "Refusé : " + (j.error || r.status); if (r.status === 403) sessionStorage.removeItem("mosaik-admin"); return }
    btn.textContent = "Envoyé ✓"; btn.disabled = true
    document.getElementById("msgtext").value = ""; document.getElementById("msgurl").value = ""
    dlg.close()
  })
})()
</script>`
  return new Response(html, { headers: { "content-type": "text/html; charset=utf-8", "cache-control": "no-store" } })
}

/** The referral programme's figures on the dashboard. */
function referralHtml(r, esc) {
  if (!r) return ""
  if (r.error) return `<h1 style="margin-top:28px">Parrainage</h1><div class="sub">Indisponible : ${esc(r.error)}</div>`
  const t = r.totals || {}
  const line = (label, v) => `<tr><td>${label}</td><td class="n">${v ?? 0}</td></tr>`
  const top = (r.top || []).map(x => `<tr><td>${esc(x.code)}${x.paying ? " 💳" : ""}</td><td class="n">${x.ok}</td><td class="n">${x.pending}</td><td class="n">${x.earned}</td><td class="n">${x.capped}</td></tr>`).join("")
    || `<tr><td colspan="5" class="dim">Aucun parrain</td></tr>`
  const days = Object.entries(r.perDay || {}).sort((a, b) => b[0].localeCompare(a[0])).slice(0, 14)
    .map(([d, v]) => `<tr><td>${esc(d)}</td><td class="n">${v.phones || 0}</td><td class="n">${v.invited || 0}</td><td class="n">${v.validated || 0}</td></tr>`).join("")
    || `<tr><td colspan="4" class="dim">Aucune donnée</td></tr>`
  return `<h1 style="margin-top:28px">Parrainage et Premium d'accueil</h1>
<div class="grid">
  <div class="card"><h2>Totaux</h2><table>${line("Appareils accueillis", t.phones)}${line("Accueil ou jours gagnés en cours", t.giftActive)}${line("Filleuls inscrits", t.invited)}${line("Filleuls validés", t.validated)}${line("Parrains avec un filleul validé", t.referrers)}${line("Jours gagnés donnés", t.earnedDays)}${line("Jours refusés (plafond)", t.cappedDays)}${line("Appareils abonnés connus", t.paying)}</table></div>
  <div class="card"><h2>Meilleurs parrains</h2><table><tr><th>Code</th><th class="n">Validés</th><th class="n">En attente</th><th class="n">Jours</th><th class="n">Plafond</th></tr>${top}</table></div>
  <div class="card"><h2>Par jour</h2><table><tr><th>Jour</th><th class="n">Nouveaux</th><th class="n">Invités</th><th class="n">Validés</th></tr>${days}</table></div>
</div>`
}

/** What referral.js needs from here. */
function helpers(env) {
  return {
    body, json, checkInstall, hash, normKey, Problem,
    sign: (e, payload) => sign(e, payload),
    stripe: (e, method, path, form) => stripe(e, method, path, form),
    // Tests move the clock forward (TEST_MODE only, never set in production).
    now: req => (testMode(env) && Number(req.headers.get("x-test-now"))) || Date.now(),
  }
}

/** TEST_MODE=1 (local tests only): never with a live Stripe key, whatever the settings say. */
function testMode(env) {
  return env.TEST_MODE === "1" && !/^[sr]k_live_/.test(String(env.STRIPE_SECRET || ""))
}

/** Tests only (TEST_MODE=1): puts a KV value, such as a paid licence. */
async function testKv(req, env) {
  const { key, value } = await body(req)
  await env.LICENSES.put(String(key), typeof value === "string" ? value : JSON.stringify(value))
  return json({ ok: true })
}

/** The request's JSON object, read up to `max` bytes (a larger one is refused before parsing). */
async function body(req, max = 64 * 1024) {
  if (Number(req.headers.get("content-length") || 0) > max) throw new Problem("request too large", 413)
  let text = ""
  if (req.body) {
    const reader = req.body.getReader()
    const dec = new TextDecoder()
    let size = 0
    for (;;) {
      const { done, value } = await reader.read()
      if (done) break
      size += value.byteLength
      if (size > max) { reader.cancel().catch(() => {}); throw new Problem("request too large", 413) }
      text += dec.decode(value, { stream: true })
    }
    text += dec.decode()
  }
  let v
  try { v = JSON.parse(text) } catch { throw new Problem("bad request") }
  if (!v || typeof v !== "object" || Array.isArray(v)) throw new Problem("bad request")
  return v
}

function json(o, status = 200) {
  return new Response(JSON.stringify(o), { status, headers: { "content-type": "application/json" } })
}

function page(title, text, extra = "", lang = "en") {
  const esc = s => s.replace(/[&<>"]/g, c => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" })[c])
  return new Response(
    `<!doctype html><html lang="${lang}"><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>${esc(title)}</title>` +
    `<style>body{font:17px system-ui,sans-serif;max-width:30em;margin:15vh auto;padding:0 16px;text-align:center;background:#0b0b10;color:#eee}` +
    `.b{display:inline-block;padding:12px 22px;border-radius:24px;background:#7c5cff;color:#fff;text-decoration:none}</style>` +
    `<h1>${esc(title)}</h1><p>${esc(text)}</p>${extra}`,
    // The /done page shows a licence key: never kept by a cache, never sent on as a referrer.
    { headers: { "content-type": "text/html; charset=utf-8", "cache-control": "no-store", "referrer-policy": "no-referrer", "x-frame-options": "DENY" } },
  )
}

const b64url = bytes => btoa(String.fromCharCode(...bytes)).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "")
const b64decode = s => Uint8Array.from(atob(s), c => c.charCodeAt(0))
const hex = buf => Array.from(new Uint8Array(buf), b => b.toString(16).padStart(2, "0")).join("")

function timingSafeEqual(a, b) {
  if (a.length !== b.length) return false
  let d = 0
  for (let i = 0; i < a.length; i++) d |= a.charCodeAt(i) ^ b.charCodeAt(i)
  return d === 0
}

export const _test = { sign, hash, normKey, newKey, verifyStripe, activeUntil }
