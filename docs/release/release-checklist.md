# Before publishing Mosaik

What is left before 1.0.0 stable: [stable-1.0.md](stable-1.0.md).

The published app is built by `tools/build-release.sh`: Rust engine only (no Go, no AGPL code;
Signal is the engine's own Rust client), premium on, ID `chat.mosaik`, version from `versionName` in
`android/app/build.gradle.kts`, signed with the release key. Output: `dist/mosaik-<version>.apk`.
`tools/rust-notices.py` (run by the script) writes the third-party notices and fails on any
licence outside the allowed list.

Test builds stay `app.omnichat.experimental`, signed with the debug key, so they install over
the phone's test app with its accounts. After a release build, the next test build must rebuild
the engine (not `SKIP_RS=1`): the release engine only unlocks premium in the release APK.

## Decided (21 Nov 2026)

- Application ID `chat.mosaik` (can never change once published). Version 1.0.0.
- Distribution: first as an APK on GitHub Releases (repository `mosaik`), payments by Stripe.
  Google Play / App Store later: they require their own billing (Play Billing, StoreKit) for
  digital goods, so Stripe checkout must be replaced there (see "Store builds" below).
- Licence of Mosaik's own code: PolyForm Strict 1.0.0 (`LICENSE`, shown in About). Source
  readable; personal noncommercial use only; changes only for pull requests (CONTRIBUTING.md);
  commercial use per COMMERCIAL.md.
- Snapchat is in the app by default (`-Psnapchat=false` leaves it out).

## Keys (in `lab/secrets/`, never committed)

- `mosaik-release.jks` + `release-signing.properties`: the release signing key and its password.
  **Keep a copy elsewhere** (password manager + offline copy). Losing it means no published
  install can ever be updated; users would have to uninstall and log in again.
- `release.env`: the release key's certificate SHA-256, built into the release engine so premium
  only runs in our signed APK.
- `premium-signing.key`: the licence signing key (licence server). Same care.

## Publisher and legal notice

- The publisher's legal name, postal address and contact e-mail are in **no file at all**: they
  are secrets of the licence Worker (`wrangler secret put LEGAL_NAME`, `LEGAL_ADDRESS`,
  `LEGAL_EMAIL`), shown only at `/legal`, after a tap (a POST limited per connection, so
  search engines, archives and scrapers don't get them). Online selling requires them, easily
  reached (Swiss UWG art. 3 al. 1 let. s; for EU buyers, Consumer Rights Directive art. 6(1)(b)-(c)).
- `TERMS.txt` section 1 and `PRIVACY.txt` section 1 say the publisher is an individual in
  Switzerland and link to `/legal` (FADP art. 19, GDPR art. 13, by reference).
- Everywhere else only the pseudonym: `Required Notice: Copyright 2026 kotazo` (LICENSE), About
  ("Published by kotazo"), the README, release notes, the desktop app. Never put the real name,
  address or personal e-mail in a file, a commit, a store text or a page of the Worker.
  `tools/publish-source.sh` refuses an export that has them anywhere (patterns in
  `lab/identity-patterns.txt`, never committed).
- Changing the address (domiciliation address, company) or the e-mail: the three secrets only,
  then the Stripe public details (Settings > Business > Public details): Stripe prints that address
  on every receipt and invoice it sends.
- Google Play: a trader account shows its address and phone publicly on the store listing; use the
  business address there, never the home address.
- Not reviewed by a lawyer.

## Premium: what must be set (placeholders until Stripe production)

The engine checks the licence itself (`rust/omnicore/src/premium.rs`). A release engine
(`RELEASE=1`, set by `tools/build-release.sh`) **does not compile** unless all three are set,
so the published app can never be a development build with everything unlocked:

| Value | Where | Placeholder now |
|---|---|---|
| `PREMIUM_PUBLIC_KEY` | `lab/secrets/premium.env` | from `node tools/premium-keys.mjs` |
| `LICENSE_SERVER` | `lab/secrets/premium.env` | `https://omnichat-license.<account>.workers.dev` (= `ORIGIN` in wrangler.toml) |
| `PREMIUM_CERT_SHA256` | `lab/secrets/release.env` | `apksigner verify --print-certs dist/mosaik-*.apk` (SHA-256) |
| `SIGNING_KEY` (private key) | `wrangler secret put` | printed by `tools/premium-keys.mjs` |
| `STRIPE_SECRET` | `wrangler secret put` | `sk_test_…` now, `sk_live_…` for production |
| `STRIPE_WEBHOOK` | `wrangler secret put` | `whsec_…` of the webhook below |
| `PRICES` | private copy of `server/license/wrangler.toml` | `{"plus_monthly":"price_…",…}` (empty now) |
| KV namespace `id` | same | `REPLACE_WITH_KV_NAMESPACE_ID` |
| `ORIGIN` | same | `https://omnichat-license.REPLACE.workers.dev` |

End-to-end test with Stripe test mode before going live: buy (test card 4242…), back through
`omnichat://premium?session=…` (or reopen the plans screen: the pending payment is claimed),
the plan shows Active; "I have a licence key" on a second phone; "Remove the plan from this
phone" then the key again; cancel on the subscription page, then the plan ends at the period's
end; refund in Stripe, then the plan ends within 12 h online; offline for > 14 days, then the
licence is "expired: connect to the internet"; set the clock back a month, then refused.

What a patched APK cannot do: the engine re-reads the APK's signing certificate and refuses
ghost mode, scheduled messages, extra accounts, view once unseen and deleted messages. The
features gated only in Kotlin (saving media, reminders, contact activity) can be unlocked by
a dex patch; move their checks into the engine if that matters.

## Payments

- Stripe is in live mode on the Mosaik account since 25 Nov 2026 (live prices, secrets and
  webhook set by `lab/secrets/stripe-live.py`).

## Licence of Mosaik's own code

PolyForm Strict 1.0.0 since 17 December 2026 (`LICENSE`, `android/app/src/rust/assets/LICENSE.txt`,
About, kept identical; the official text, untouched): read and use for personal, noncommercial
purposes, no changes and no redistribution. CONTRIBUTING.md adds a narrow permission to fork,
change and compile for a pull request; COMMERCIAL.md covers individual plans (professional use
by the subscriber) and the commercial/OEM licence on quote. Versions from 1.0.0-beta.4 until then
stay under PolyForm Shield 1.0.0, earlier ones under PolyForm Noncommercial 1.0.0, as published. Being the
licensor, kotazo still sells Mosaik Plus/Premium.
Shipped Rust crates are all MIT/Apache/BSD/ISC/Zlib/Unicode/MPL-2.0 (uniffi): compatible.
JNA is used under Apache-2.0. `wacore-libsignal` (MIT AND BSD-3-Clause): releases up to 0.7.0
carried 31 files copied from Signal's AGPL libsignal (oxidezap/whatsapp-rust#1828); PR #1842
(merged 5 Nov 2026) replaced them with a new engine. The pinned commit (cfa157d, 19 Nov 2026) is
after it and has no AGPL or Signal Messenger header left (checked 24 Nov 2026). Never pin a
release or commit from before 5 Nov 2026.

## Publishing the source

The source is public from 1.0.0 on, in `kota-zo/Mosaik` (decided 4 Dec 2026). The working history
stays private: `tools/publish-source.sh <version>` builds one commit per version on the local
branch `public`, without the paths in `tools/publish-exclude.txt` (internal notes, the export
tooling), and refuses private paths, secrets and AI tool mentions. It prints the push command;
push only with the author's go-ahead.

- Never in git: `lab/` (keys, call logs, `device.db`), `whatsapp-qr.png`, `ref/`.
- Contributions are accepted under the contributor licence agreement in `CONTRIBUTING.md`.
- Anyone can build Mosaik with their own premium key: accepted (decided 4 Dec 2026).

## Network risks

- WhatsApp, Instagram, Telegram and Discord have not authorised Mosaik. Meta may block or ban
  accounts that use an unofficial client, and Discord's terms forbid third-party clients
  (accounts have been banned for it). The terms of use say so.
- Telegram requires apps on its API to follow its terms (https://core.telegram.org/api/terms),
  including a privacy policy and the app's own API ID (TELEGRAM_API_ID/HASH at build time).

## GitHub Releases and the in-app updater

- The repository is `kota-zo/Mosaik` (public; it holds the README, the licence and the releases,
  not the source). Another one: `-PsourceUrl=https://github.com/<owner>/<repo>`.
- One app per release until 1.0.0: the phone's betas (`v1.0.0-beta.N`, pre-release, the APK
  only) and the computer app (`v0.2.x`, the installers and `latest.json` only). Never copy one
  app's files into the other's release. From 1.0.0 on, one release for both, with the same
  version (see [stable-1.0.md](stable-1.0.md), Publishing).
- Betas: `versionName` `1.0.0-beta.N`, published as a GitHub **pre-release**. A beta build is
  offered the next betas and the releases; a release build only releases.
- Each release: `versionCode` +1 and a new `versionName` in `android/app/build.gradle.kts`, then
  `tools/build-release.sh`, then a GitHub release tagged `v<versionName>` with
  `dist/mosaik-<version>.apk` attached (name it `mosaik-<version>-arm64-v8a.apk` once there are
  several ABIs). Paste the `sha256sum` line in the release notes (written from
  `docs/release/notes-template.md`: download first, safety line once near the end).
- The updater (published APK only, `BuildConfig.UPDATER`) reads `/releases/latest`, downloads the
  APK over HTTPS, checks GitHub's SHA-256 of the asset, then that the APK is `chat.mosaik`, has
  a higher versionCode and the same signing key, and only then opens Android's installer (the
  user confirms; Android asks once to allow installs from Mosaik). Nothing installs silently.
  No release yet or no repository: "No version is published on GitHub yet", nothing else.
- A private repository answers 404 to the app: the releases must be public.

## Store builds (later)

- Google Play: `-Pupdater=false`, remove `REQUEST_INSTALL_PACKAGES` from the manifest, replace
  Stripe with Play Billing, set `PREMIUM_CERT_SHA256` to the **Play app signing** certificate
  (Play re-signs the APK), declare `FOREGROUND_SERVICE_SPECIAL_USE`, `USE_FULL_SCREEN_INTENT`,
  `SCHEDULE_EXACT_ALARM`, `REQUEST_IGNORE_BATTERY_OPTIMIZATIONS` and location in the Play Console
  forms. Unofficial clients of WhatsApp/Instagram/Discord/Snapchat are likely to be refused.
- App Store: no iOS app yet.

## Licence server

Deployed with `tools/deploy-server.sh lab/secrets/license-wrangler.deploy-beta41.toml` (never
`wrangler deploy` alone): the server is the Worker `omnichat-license`, reached at
https://mosaik.mosaik-app.workers.dev through the relay `mosaik` (server/license/proxy.js). The
old address stays up for good, older apps use it ([../server-rename.md](../server-rename.md)).

## Test on the phone before release

- WhatsApp: login, chats, names and group pictures, mentions, media, voice notes, polls,
  statuses, voice calls both ways.
- Instagram: login with the instagram.com page, chats, shared reels (preview card), media,
  stories, notes, requests.
- Telegram: login (phone, code, password), chats, pictures, media.
- Discord: never tried with a real account (login with captcha and 2FA, messages, files).
- The full list for 1.0.0, with Messenger, TikTok, Signal, Snapchat, Premium, the updater and
  the desktop app: [stable-1.0.md](stable-1.0.md).
