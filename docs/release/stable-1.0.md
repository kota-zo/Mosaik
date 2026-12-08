# Mosaik 1.0.0 (stable): what is left

State checked on 4 Dec 2026. The general rules for publishing are in
[release-checklist.md](release-checklist.md).

## Already done

- Stripe is in live mode on the Mosaik account (since 25 Nov 2026): live prices, live webhook.
- The licence Worker is deployed: `/privacy`, `/terms` and `/plans` answer.
- Betas 1, 2 and 3 are published as pre-releases on `kota-zo/Mosaik`. The last one is
  `v1.0.0-beta.3`, versionCode 16.
- The release signing key, premium keys and release values are in `lab/secrets/`;
  `tools/build-release.sh` builds the published APK.
- The published APK has no SMS permissions (Play Protect blocks them outside the Play Store).

## Blockers

The stable version ships only when every line is closed. A feature that is not finished is
hidden in 1.0, never shown and then failing.

| # | What | State |
|---|---|---|
| 1 | Show only what exists: every network's capabilities are exact, and the Android and desktop interfaces hide what is not declared (polls, attachments, calls…) | in progress (session "masquer l'absent") |
| 2 | Signal: send photos (then videos and files) | in progress (same session) |
| 3 | WhatsApp: profile pictures not shown | in progress (same session) |
| 4 | WhatsApp: hanging up does not end the call; the other side only sees "reconnecting" | in progress (session "raccrocher") |
| 5 | WhatsApp video calls start as voice calls | to fix, or hide video calls in 1.0 |
| 6 | Telegram and Instagram calls not finished | hidden in 1.0 unless finished (covered by 1) |
| 7 | Discord never tried with a real account (login with captcha and 2FA, messages, files) | needs the user |
| 8 | Phone to computer session sharing | plan waiting for the user's decision: in 1.0 or later |
| 9 | Full test pass on the phone, network by network (list below) | after 1 to 8 |

## Not blocking, to decide

- Premium checks done only in Kotlin (saving media, reminders, contact activity) can be
  unlocked by patching the APK. Moving them into the engine makes them as hard to bypass as the
  others.
- [release-checklist.md](release-checklist.md) was brought up to date on 4 Dec 2026 (Signal is in the
  engine; Stripe and the Worker are live).

## Test pass before publishing

Between the test accounts only (`lab/comptes-de-test.md`). Every test media is a plain coloured
screen with a short description, deleted as soon as the test is over.

- WhatsApp: login, chats, names, profile and group pictures, mentions, media, voice notes,
  polls, statuses, voice calls both ways (hanging up ends the call on both sides).
- Instagram: login, chats, shared reels, media, stories, notes, requests.
- Messenger, TikTok: login, chats, media, what each one declares.
- Telegram: login (phone, code, password), chats, pictures, media.
- Signal: link, chats, photos, groups.
- Discord: see blocker 7.
- Snapchat: chats, snaps, sending.
- Premium: purchase, a key on a second phone, removal, trial code.
- Updater: a beta 3 install is offered 1.0.0.
- Desktop: login, chats, sending, on Linux and Windows.

## Publishing

**From 1.0.0 on, one release for both apps** (decided 8 Dec 2026). Until then the phone app
(`1.0.0-beta.N`, a pre-release) and the computer app (`0.2.x`, not a pre-release) have their own
release each: both apps read their version from the release's tag, and the desktop app (not a
beta) skips pre-releases. From 1.0.0 both apps carry the same version: the desktop app goes from
0.2.x to 1.0.0 (`desktop/package.json`, `desktop/src-tauri/tauri.conf.json` and `Cargo.toml`),
and each later version ships for both at once (1.0.1, 1.1.0…). There is a single release
`v<version>`: the APK, the Windows and Linux installers, `latest.json` and the signatures
zip. The two workflows (`release.yml`, `desktop.yml`) already add their files to an existing
draft of the same tag. The notes come from one file covering both apps: `desktop.yml` reads
`notes-desktop-<version>.md`, so it has to read the same notes as the APK. No more copies of one
app's files in the other's release (beta 4's Linux files made the web page think Windows wasn't
out).

1. `versionCode` 17 and `versionName` "1.0.0" in `android/app/build.gradle.kts`.
2. `tools/build-release.sh`, then `sha256sum dist/mosaik-1.0.0.apk`.
3. A GitHub release (not a pre-release) tagged `v1.0.0` on `kota-zo/Mosaik`, with the APK and
   its SHA-256 line. Published only with the user's go-ahead.
4. Desktop installers: `RELEASE=1 tools/build-desktop.sh` (Linux: .deb, .rpm, AppImage), then
   `RELEASE=1 MOSAIK_TARGET=windows tools/build-desktop.sh`, attached to the same release if the
   desktop app ships in 1.0, with `dist/latest.json` (signed updates: tools/desktop-update-keys.md).
   Then the AUR package: packaging/aur/PKGBUILD (`_ver`, `updpkgsums`, `.SRCINFO`).
5. The source: `tools/publish-source.sh 1.0.0` on the release commit, then the push it prints
   (with the user's go-ahead).
