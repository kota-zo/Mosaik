# Omnichat licence server

A Cloudflare Worker that sells Omnichat Premium through Stripe Checkout and hands out
signed licence tokens. Nothing else: no accounts, no tracking, no message data.

## How a purchase works

1. In the app, Premium → a plan. The engine calls `POST /checkout` with the plan and a random
   install ID; the Worker creates a Stripe Checkout session and the app opens its page in
   the browser.
2. The buyer pays on Stripe's page. Stripe sends them to `/done`, which opens
   `omnichat://premium?session=cs_…` in the app.
3. The engine calls `POST /claim` with the session. The Worker checks with Stripe that it is
   paid, creates a licence (key `XXXXX-XXXXX-XXXXX-XXXXX`) and returns a token.
4. The token is renewed with `POST /refresh` while the licence is active (subscriptions:
   Stripe webhooks keep the period and status up to date; refunds and chargebacks end it).
5. On another phone or after a reinstall: Premium → "I have a licence key" → `POST /activate`.
   A licence works on 3 phones; a fourth replaces the one not seen for the longest.

## Prices by country

Lower prices where incomes are lower, chosen from the country Cloudflare sees:

- Group `b`, the World Bank's upper-middle-income countries (Brazil, Mexico, Türkiye, South
  Africa…), and group `c`, its lower-middle and low-income ones (India, Nigeria, Egypt, the
  Philippines…). The lists are `REGION_COUNTRIES` in `worker.js`; the `REGION_COUNTRIES`
  setting replaces them. High-income countries pay `PRICES`.
- In Stripe, each group's prices are added to the same products as the usual ones (Plus,
  Premium, Extra Privacy), then listed in `REGIONAL_PRICES`:
  `{"b": {"plus_monthly": "price_…", …}, "c": {…}}`. A group or plan without a price there
  keeps the usual one. The app needs no change: it shows what `/plans` sends.
- The group stays with the licence: the subscription page offers that group's prices only
  (one portal configuration per group), wherever it is opened from.
- Someone abroad through a VPN gets the lower price; nothing refuses it. The dashboard counts
  `regional_price` purchases and `regional_card_elsewhere`, the ones paid with a card from
  outside the group, to see whether it happens.

## Why patching the app doesn't unlock it

- Tokens are Ed25519-signed by this Worker. The app's native engine (omnicore, compiled into a
  `.so`) holds the public key and checks the signature, the install, and the expiry.
  Rewriting the Kotlin/Java code (what Morphe/ReVanced-style patchers do) changes nothing:
  the engine itself refuses ghost mode, scheduled messages and view-once without telling.
- The engine reads the running APK's signing certificate from the APK file itself (v2/v3
  signing block) and compares it with Omnichat's. A patched APK is re-signed with another
  key, so premium stays off there even with a valid token.
- Tokens are bound to one install and last two weeks, so a shared token is useless elsewhere
  and a cancelled subscription stops on its own.

What remains possible: patching the native engine's machine code. That is far more work
than a dex patch and has to be redone for each release.

## Welcome Premium and referrals

`referral.js`, a SQLite Durable Object (`REFERRALS_DO`), so KV gets no writes from it.

- `POST /welcome {install, device, key?, networks?, ref?, ticket?}`: the app's call, at most
  once a day. A phone seen for the first time gets `WELCOME_DAYS` of Premium (once per hashed
  Android ID, so not again after a reinstall). The answer holds the phone's invitation code and
  link, its counts and a `premium_gift` token while gift days are left.
- `POST /welcome/share {install, device, to}`: the phone's given Premium for another device of
  its owner, the paired computer (install `to`), which asks the phone over their link: a token
  bound to `to`, ending with the phone's days. The asking install must be one seen with that
  phone; `SHARE_MAX` devices (default 2), a device silent for 30 days makes room, a device takes
  the days from one phone at a time, `SHARES_PER_IP` a day per connection (default 50). A paid
  licence goes over the link as its key: the computer is one of the licence's `MAX_DEVICES`.
- `POST /invite {install, device, code, ticket?}`: an invitation code, during the first week.
- `GET /r/<CODE>`: the page of an invitation link: the newest APK from GitHub Releases, then
  `mosaik://invite?code=<CODE>`.
- A friend counts after 3 different days seen by the server and at least one network: the
  friend gets `REF_INVITEE_DAYS`, the referrer `REF_REFERRER_DAYS` (on Stripe as a later
  `trial_end` when the referrer pays a subscription), at most `REF_CAP_DAYS` in advance.
- With `TURNSTILE_SITEKEY` (var) and `TURNSTILE_SECRET` (secret) set, an invitation needs a
  single-use ticket that the page gives after Cloudflare Turnstile's check.
- The answer also gives the rules as applied (`needDays`, `needNetworks`, `codeDays`) and each
  invited friend's progress (`friends: [{days, counted}]`, nothing else about them).
- `POST /leaderboard {install, device?}`: the best referrers this month and all time (`BOARD_SIZE`,
  default 10), last month's winners and the phone's own place. Only a place, a count and the
  name a referrer chose to show (`POST /leaderboard/me {install, device, show, name}`; hidden by
  default); never a code, device or install. Kept 5 minutes; `BOARD_PER_IP`,
  `BOARD_NAMES_PER_IP` a day per connection.
- Monthly bonus: the Worker's cron (`[triggers] crons` in `wrangler.toml`) gives the top
  `REF_MONTH_WINNERS` (3) referrers of the month that ended `REF_MONTH_BONUS_DAYS` (30) like
  referral days, once per month however often it runs (months before `REF_MONTH_BONUS_FROM`,
  default `2026-12`, are never paid).
- `/admin` shows the figures. Test: `node server/license/test/referral-flows.mjs` (runs
  `wrangler dev` locally with a stand-in for Stripe and Turnstile; nothing is deployed).

## Limits against abuse

- A licence is only created for a checkout this Worker opened (its `metadata.plan`), with a key
  derived from the session, so two crossing requests make one licence.
- A licence takes at most `NEW_DEVICES_PER_MONTH` new phones in 30 days (default 6).
- Reports, suggestions, trial codes and new phones are counted per connection and per day in the
  Referrals object (not KV): `REPORTS_PER_IP`, `SUGGESTIONS_PER_IP`, `TRIALS_PER_IP`,
  `NEW_PHONES_PER_IP`. The address is kept only as a keyed hash, deleted the next day.
- `REF_MONTH_MAX` limits the friends a referrer is rewarded for in 30 days.
- Request bodies are capped (64 KB, 2 MB for `/report`); Stripe's error texts stay in the log.
- `/admin` takes its key in the `x-admin-key` header (`?key=` still works).
- Test: `node server/license/test/licence-flows.mjs`.

## Setting it up

```sh
cd server/license
npm i -g wrangler               # once
wrangler login
wrangler kv namespace create LICENSES        # put the id in wrangler.toml
node ../../tools/premium-keys.mjs            # prints PREMIUM_PUBLIC_KEY, and the private key
wrangler secret put SIGNING_KEY              # the private key printed above
wrangler secret put STRIPE_SECRET            # sk_test_… first, sk_live_… later
wrangler secret put STRIPE_WEBHOOK           # after creating the webhook below
wrangler deploy
```

In Stripe: create the products (Plus, Premium) with a monthly and a yearly price each, and
put the price IDs in `PRICES` as JSON: `{"plus_monthly": "price_…", "plus_yearly": "price_…",
"premium_monthly": "price_…", "premium_yearly": "price_…", "privacy_monthly": "price_…", "privacy_yearly": "price_…"}` (subscriptions only: no
lifetime plan is sold; a `…_lifetime` entry is ignored, lifetime licences already paid stay valid). `GET /plans` returns them with their amounts as Stripe has them. Keep the account's
own values (KV ID, prices, URL) in a private copy of `wrangler.toml` outside git and deploy
with `wrangler deploy -c <that file>`. Add a webhook to
`https://<worker>/webhook` with the events `checkout.session.completed`,
`customer.subscription.updated`, `customer.subscription.deleted`, `invoice.paid`,
`charge.refunded`, `charge.dispute.created`, `charge.dispute.closed`. A step that fails (Stripe
unreachable while a refund ends a subscription) answers 502, so Stripe sends the event again.

Prices in the visitor's money: on each price in Stripe, add amounts in other currencies
("currency options": EUR and USD next to the CHF price). `/plans` then gives francs in
Switzerland and Liechtenstein, euros in the euro area and dollars elsewhere (from the country
Cloudflare sees), and `/checkout` charges in that money. A price without that currency keeps its
own. A coupon of an amount off needs that amount in each currency; a percentage works in all.

An offer on the first month (Christmas, for example): in Stripe, create a coupon with
**Duration: Once** (a percentage or an amount off), then put in the private `wrangler.toml`
`PROMO = '{"coupon": "<coupon ID>", "plans": ["plus_monthly", "premium_monthly", "privacy_monthly"],
"from": "2026-12-10", "until": "2026-12-31", "name": "christmas"}'` and deploy. From `from` to
`until` (UTC days, both included) `/plans` gives those monthly plans a `promo` (reduction, the
first month's price, end) that the apps show, and `/checkout` applies the coupon (after the trial
when there is one: it is the first paid month). Remove `PROMO` (or let `until` pass) to end it.
An optional `"title"` names the offer on the badge, by language: `"title": {"en": "New Year
offer", "fr": "Offre du Nouvel An"}` (or one text for all); the apps take their language's, then
`en`, then their own text (`"christmas"`: "Christmas offer", any other name: "Special offer").
So a new offer (its reduction, dates, plans and title) needs no app update, only a deploy.
The coupon's duration is "once" (the first paid month) or "repeating" for 2 to 12 months: then
`/plans` adds `"months"` and the apps say "… a month for the first 3 months" (older apps only
show the first month's price, the checkout still applies all the months).

The app build needs (in `lab/secrets/premium.env`, read by the build scripts):

```sh
PREMIUM_PUBLIC_KEY=…                 # from tools/premium-keys.mjs
PREMIUM_CERT_SHA256=…                # apksigner verify --print-certs app-release.apk (SHA-256)
LICENSE_SERVER=https://<worker>
```

Without them the build is a development build with everything unlocked.

## Popups (messages, sharing, free trials)

The app asks `POST /popups` (at most every 6 h, over the inbox) and shows the first popup it
hasn't shown yet: a message, a "share Mosaik" button, a link, the plans, or a free Premium
trial started with one tap (no code, no card; once per phone, phones that had a trial don't
get it). The Worker keeps the list in KV under `popups`; without it, `DEFAULT_POPUPS` in
`worker.js` (7 days of Premium for versionCode 17 and later, and "Mosaik is better with
friends" after 3 days).

```sh
wrangler secret put ADMIN_KEY                      # once
export LICENSE_SERVER=https://<worker> ADMIN_KEY=…
node tools/popups.mjs list                         # what phones get now
node tools/popups.mjs get > popups.json            # edit, then:
node tools/popups.mjs set popups.json
node tools/popups.mjs reset                        # back to the defaults
```

A new `id` is a new popup (each phone shows an id once, or again after `repeat_days`). Who
sees it: `tiers`, `min_version`/`max_version` (versionCode), `min_days` since install,
`from`/`until`, `share` (percent of phones). The format is described in `tools/popups.mjs`.

## Messages to one phone

A reply to a report or an idea: the dashboard (`/admin?format=html`) has a "Répondre" button
on each one that carries the phone's reference, or:

```sh
export LICENSE_SERVER=https://<worker> ADMIN_KEY=…
node tools/messages.mjs send <reference> "Thanks, it's fixed in beta 6!" [https://discord.gg/…]
node tools/messages.mjs list <reference>          # and whether the phone got it
node tools/messages.mjs delete <reference> [id]
```

The app shows it once, as a popup, the next time it asks `/popups` (every 6 hours, when it is
opened). It already sends its install ID there, and the reference of its reports and ideas is
a hash of that ID (`premium.rs` `report_id`), so versions already installed get messages too;
the server computes the reference for the request and keeps nothing more. Text only, 600
characters at most, with at most one https link to github.com, discord.gg, discord.com,
mosaik.chat or this server. Ideas sent with Extra Privacy carry no reference: no reply is
possible to them. Extra Privacy's "delete what was collected" deletes the messages too.

## Tax

Selling to consumers in the EU and Switzerland means VAT on digital services. With
`AUTOMATIC_TAX=1` Stripe Tax computes it, but registering and filing stays with the seller.
A merchant of record (Stripe Managed Payments where available, Paddle, Lemon Squeezy) takes
that on instead, for a higher fee.
