<p align="center"><img src=".github/icon.png" width="128" alt="Mosaik logo"></p>

<h1 align="center">Mosaik</h1>

<p align="center"><b>All your messages in one app, on Android, Windows and Linux.</b><br>
WhatsApp · Instagram · Messenger · Telegram · Signal · Discord · Snapchat · TikTok</p>

<p align="center">
  <a href="https://kota-zo.github.io/Mosaik/download/"><img src=".github/download.svg" width="320" alt="Download Mosaik (APK)"></a>
</p>

<p align="center"><a href="https://kota-zo.github.io/Mosaik/">Website</a> · <a href="https://kota-zo.github.io/Mosaik/faq/">FAQ</a> · <a href="https://kota-zo.github.io/Mosaik/fr/">En français</a></p>

<p align="center">
  <a href="https://github.com/kota-zo/Mosaik/releases"><img alt="Latest version" src="https://img.shields.io/github/v/release/kota-zo/Mosaik?include_prereleases&label=latest&color=6D5BFF"></a>
  <img alt="Android 10+" src="https://img.shields.io/badge/Android-10%2B-3A7BFF">
  <img alt="Windows and Linux" src="https://img.shields.io/badge/desktop-Windows%20%C2%B7%20Linux-3A7BFF">
  <a href="https://discord.gg/Nzz67Vp6ZQ"><img alt="Discord" src="https://img.shields.io/badge/Discord-join-5865F2"></a>
</p>

<p align="center">One inbox, each network with its own look or one unified look.<br>
Mosaik connects straight from your device to each network: no server in the middle reads your messages.</p>

<p align="center"><img src=".github/social-preview.png" width="720" alt="Mosaik: all your messages in one app, on Android, Windows and Linux"></p>

## Install

### On Android

1. Tap **Download** above: the newest APK comes down.
2. Open it. Android asks once to allow installs from your browser: allow it.
3. Sign in to your networks.

Android 10 or newer, 64-bit phone. Mosaik offers its next versions itself (Settings → About Mosaik).

### On a computer (Windows, Linux)

Download the app from the [download page](https://kota-zo.github.io/Mosaik/download/), then:

| System | Install |
|---|---|
| Windows 10 or 11 | open `Mosaik_<version>_x64-setup.exe` |
| Ubuntu, Debian | `sudo apt install ./Mosaik_<version>_amd64.deb` |
| Fedora | `sudo dnf install ./Mosaik-<version>-1.x86_64.rpm` |
| Any Linux | `chmod +x Mosaik_<version>_amd64.AppImage && ./Mosaik_<version>_amd64.AppImage` |

The computer app is a preview, with the same engine as the phone.

### For your AI assistant (Windows, macOS, Linux)

Let your AI assistant read and answer your messages, and even take your calls, from your own
computer. With [Node.js](https://nodejs.org) installed, one command finds your AI apps and adds
Mosaik to them:

```bash
npx -y mosaik-mcp setup
```

Then ask your assistant to connect WhatsApp or Instagram. Reading is free; replying, calls and
automations are paid plans. Everything else is in [mosaik-mcp's guide](rust/mosaik-mcp/docs/guide.md)
and on [its page](https://kota-zo.github.io/Mosaik/mcp/).

## Networks

| Network | Chats | Calls | And also |
|---|---|---|---|
| WhatsApp | ✓ | voice and video | statuses, communities, polls, contacts and events as cards |
| Instagram | ✓ | voice | stories, notes, reels, posts, likes and comments, followers |
| Messenger | ✓ (including encrypted chats) | voice | photos, voice messages, files, reactions |
| Telegram | ✓ | voice | sticker packs, channels, topics |
| Signal | ✓ (linked as a second device) | | photos, files, voice notes, disappearing messages |
| Discord | ✓ | voice | servers and channels, bot buttons and menus |
| Snapchat | ✓ | | Snaps, stories, saved messages |
| TikTok | ✓ | | For You and Following, likes, comments, follows |

## What you get

- **Several accounts on every network**: personal and work side by side, with a default account
  per network.
- **Ghost mode**: read without sending read receipts or "typing…" (Plus), and go fully unseen
  with Premium (not online, stories and view-once unseen). A Quick Settings tile turns it on and off.
- **Auto-save in chat**: Snapchat messages are kept as they arrive, and old ones are caught up.
- **Scheduled messages and reminders**, quick replies, follow-ups (who waits for you).
- **Focus modes**: quiet some networks or chats for work, sleep or anything you choose, from a
  Quick Settings tile too.
- **Voice messages**: one clean player everywhere, with playback speed, and voice-to-text on
  your phone.
- **Instagram and TikTok social features**: stories, reels, posts, likes, comments, follows.
- **Contacts**: link a chat to a person's contact card, so names stay right on every network.
- **Search** across all messages and voice transcripts.
- **Tablets and foldables**: two panes side by side on large screens.
- **6 languages**: English, French, German, Spanish, Italian and Portuguese.

## Free, Plus and Premium

| | Free | Plus | Premium |
|---|---|---|---|
| All networks, chats, calls, search | ✓ | ✓ | ✓ |
| Accounts per network | 1 | 3 | unlimited |
| Hide read receipts, scheduled messages, quick replies, follow-ups | | ✓ | ✓ |
| Full ghost mode, contact activity, see deleted messages, save media | | | ✓ |
| Voice to text, Instagram audience, away message, statistics | | | ✓ |

Plans are monthly or yearly, paid on Stripe's secure page and cancelled any time from the app.
An **Extra Privacy** plan adds tracker-free links and media, and chats locked one by one.
There is no lifetime offer. Prices are shown in the app.

**Premium for free: invite your friends.** Every friend who starts using Mosaik with your
invitation gives you days of Premium, and them too. The three best inviters of each month get a
bonus month. Settings → Invite friends.

## FAQ

**Is Mosaik free?**
Yes. Every network, chats, calls and search are free. Plus and Premium add more accounts and
power features; you can also earn Premium by inviting friends.

**Where are my messages?**
On your phone only. Mosaik talks directly to each network, like its official app or website
would. Our only server handles licences, invitations, anonymous usage counts (which you can turn
off) and the reports you choose to send. See the [privacy policy](https://mosaik.mosaik-app.workers.dev/privacy).

**Is it safe to use?**
Mosaik signs in like a regular browser or app, and it is built to behave like one. Still, these
networks don't officially support third-party apps, and in rare cases one may limit an account
that uses one. If an account matters a lot to you, try Mosaik with a secondary account first.

**Why isn't it on the Play Store?**
Not yet. The APK on this page is the official build; it updates itself from here.

**SMS?**
Not in the downloadable APK for now: Android blocks SMS apps installed from outside a store.

**A problem or an idea?**
Settings → Report a problem / Suggest an idea, or come and talk on
[Discord](https://discord.gg/Nzz67Vp6ZQ).

## Community and translations

Join the [Mosaik Discord](https://discord.gg/Nzz67Vp6ZQ) for news, help and ideas. Mosaik speaks
6 languages; if a sentence sounds wrong in yours, or you would like to add a language, tell us
there.

---

## For developers

This repository holds Mosaik's source code. Messages stay in a local database on the device; the
only server Mosaik runs is the licence server in `server/license/`.

| Part | What it does |
|---|---|
| `rust/omnicore/` | The engine, in Rust: one client per network (WhatsApp through [whatsapp-rust](https://github.com/oxidezap/whatsapp-rust), Instagram, Messenger, TikTok, Telegram, Discord, Signal, Snapchat), the inbox database, media, calls, Premium licence checks. Exposed to the app through UniFFI. |
| `android/` | The Kotlin / Jetpack Compose app, with one skin per network. |
| `rust/mosaik-mcp/` | mosaik-mcp: the same engine as a server for AI assistants (MCP), with its command line. See [its README](rust/mosaik-mcp/README.md). |
| `desktop/` | The Linux and Windows app: Tauri around the same engine. See [desktop/README.md](desktop/README.md). |
| `server/license/` | The Cloudflare Worker that sells and checks Premium licences (Stripe checkout) and runs invitations. |
| `tools/` | Build scripts and the licence key generator. |
| `docs/release/` | What to check before each release. |

### Building

You need Rust 1.95 or later with the Android targets, the Android SDK and NDK
(`ANDROID_HOME`, `ANDROID_NDK_HOME`) and JDK 21.

```bash
tools/fetch-refs.sh                 # whatsapp-rust, at the commit pinned in ref-versions.txt
sh tools/build-omnicore.sh          # the engine for arm64 phones and x86_64 emulators
cd android && ./gradlew assembleRelease
```

Telegram needs an app ID from my.telegram.org (`TELEGRAM_API_ID`, `TELEGRAM_API_HASH`), kept
private. `tools/build-release.sh` builds the published APK (checklist in
`docs/release/release-checklist.md`); `tools/build-desktop.sh` builds the desktop app.
GitHub can build it too: Actions → *Build the APK* puts it in a draft release, published by hand
once tested (`.github/workflows/release.yml`). The web page is `site/`, written by
`tools/build-site.py` and put online by `.github/workflows/pages.yml`.

### Contributing

Pull requests are welcome. Before your first one, read [CONTRIBUTING.md](CONTRIBUTING.md): it
contains the contributor licence agreement every contribution is accepted under.

### Licence

Mosaik is source-available, not open source: its code is under the
[PolyForm Strict License 1.0.0](LICENSE). You may read it and use it for personal, noncommercial
purposes. Changing and compiling it is allowed to prepare a pull request
([CONTRIBUTING.md](CONTRIBUTING.md)); commercial use is described in [COMMERCIAL.md](COMMERCIAL.md)
(individual Plus/Premium plans, or a commercial licence on quote for companies and resellers).
Versions published before 1.0.0-beta.4 stay under the PolyForm Noncommercial License, and those
from 1.0.0-beta.4 until this change under the PolyForm Shield License, as they came.
Third-party components keep their own licences, listed in the app under About →
Third-party licenses.

---

<sub>Mosaik is not affiliated with or endorsed by Meta, WhatsApp, Instagram, Telegram, Discord,
Signal, TikTok, Snap or LinkedIn; their names only say which networks it connects to.
[Legal notice](https://mosaik.mosaik-app.workers.dev/legal) ·
[Terms](https://mosaik.mosaik-app.workers.dev/terms) ·
[Privacy policy](https://mosaik.mosaik-app.workers.dev/privacy)</sub>
