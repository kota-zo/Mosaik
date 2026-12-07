# Mosaik for Linux and Windows

The desktop app: the same engine as on Android (`rust/omnicore`), in a [Tauri 2](https://tauri.app)
window, with Mosaik's own interface only. The per-network skins are an Android feature; the desktop
has one look, in the spirit of macOS Messages (a floating glass sidebar, a centred header,
a capsule composer). The Android `AppleColors` are its colour tokens.

## Engine and interface

The two halves only meet through one narrow bridge, so the engine can change without the
interface being rewritten:

| Part | What it does |
|---|---|
| `src-tauri/` | The shell, in Rust. It links the engine as a library (no FFI), opens it once, and forwards its changes to the interface. It also does what a webview can't: media files, call audio, voice notes, login windows, the tray, scheduled messages. |
| `src-tauri/src/engine_api.rs` | **Generated.** Every engine method the interface may call, by name, with its arguments by name. |
| `src/engine/api.gen.ts` | **Generated.** The same methods as typed TypeScript functions. |
| `src/engine/models.ts` | Reads the engine's JSON into the interface's types (Room, Message…), as `Repo.kt` does on Android. |
| `src/lib/` | The interface, in Svelte 5 and TypeScript: screens, state, components. It never sees the engine directly. |

The engine's methods take and return JSON strings. The interface calls them with
`call("method_name", {args})` (Tauri command `engine_call`, run off the UI thread because engine
methods block). The engine's changes (`{kind, room_id, event_id, network, data}`) arrive as the
`engine-change` event.

### When the engine's API changes

```bash
cd desktop && npm run gen
```

`tools/gen-bridge.py` reads the `#[uniffi::export] impl Engine` blocks in `rust/omnicore/src` and
rewrites both generated files. Methods that take or return bytes (call audio) are left out; the
shell calls those itself (`calls.rs`). Then `npm run check` shows what the interface must follow.

### What the shell adds

- `mosaik-media://` serves the engine's media to the webview, with byte ranges (videos seek).
  `file:` paths are only served once the user picked them (the shell runs the file dialogs) or
  dropped them on the window, or inside the engine's media, cache and export folders (never its
  databases or session files); `remote:` proxies Instagram and TikTok videos with the headers
  those sites ask for. The engine calls of the interface name no other file (`media.rs`).
- The main window only shows the app's own page (a strict CSP, links to the browser, no
  pop-ups); login windows only show web pages and have no access to the shell's commands.
- `login_web.rs`: networks that log in through their website (cookies) open it in its own
  window, with its own throwaway profile, and hand the cookies back once the login page is left.
- `calls.rs`: call audio (cpal), 16 kHz mono to and from the engine.
- `video.rs`: WhatsApp call video. The interface reads the camera (getUserMedia; WebKitGTK is
  told to allow it) and hands RGBA frames over; OpenH264 encodes them for the engine and decodes
  the peer's H.264, which the interface draws on a canvas.
- `whisper.rs`: voice messages to text. The engine runs whisper.cpp (built for any AVX2 processor:
  `.cargo/config.toml` sets `GGML_NATIVE=OFF`); this downloads and checks the models (Hugging
  Face, SHA-256), and the interface decodes the message to 16 kHz mono floats with Web Audio.
- `voice.rs`: voice notes, recorded and encoded to Ogg Opus with a waveform.
- `scheduler.rs`: sends scheduled messages when due.
- `tray.rs`: closing the window keeps Mosaik in the tray; the unread count is its badge.

## Developing

You need Rust 1.95 or later, Node 20 or later, `ref/whatsapp-rust` (`tools/fetch-refs.sh`) and,
on Linux, the `-dev` packages of webkit2gtk-4.1, libsoup-3.0, libayatana-appindicator3 and
libasound2. On Windows: the MSVC toolchain and WebView2 (built into Windows 10 and 11).

```bash
cd desktop
npm ci
npm run tauri dev     # the app, reloading the interface as it changes
npm run check         # types
npm run i18n          # translations (French, German, Spanish, Italian, Portuguese)
npm run dev           # the interface alone in a browser, on a mock engine
```

### Translations

Texts are written in English, in `t("…")` (shown) or `tk("…")` (kept in a list, shown later
through `t`). `tools/gen-i18n.py` finds them, takes their translations from the Android app's
tables (`I18nFr.kt`…) and, for the desktop's own texts, from `tools/i18n-desktop.json`, and
writes `src/lib/i18n.gen.ts`. It lists what has no translation yet (`--check` fails on it): add
those to the JSON file.

`MOSAIK_DATA=/some/dir` opens another profile (the default is the app's data directory,
`core-rs/` inside it). `src-tauri/examples/demo_dump.rs` fills a profile with demo chats.

## Building

```bash
tools/build-desktop.sh                  # Linux: .deb, .rpm, AppImage
MOSAIK_BUNDLES=deb tools/build-desktop.sh
PREMIUM=1 tools/build-desktop.sh        # Premium on, as tools/build-omnicore.sh
```

It reads Telegram's app ID from `lab/secrets/telegram-app.env`, like the Android build. On
Windows, run it from Git Bash: it makes the `.msi` and the NSIS installer. The installers are in
`src-tauri/target/release/bundle/`.

## Borrowed code

Only permissive licences: [Phosphor icons](https://phosphoricons.com) (MIT),
[emoji-picker-element](https://github.com/nolanlawson/emoji-picker-element) (Apache-2.0, its data
shipped in `public/emoji`), [Simple Icons](https://simpleicons.org) paths for the network logos
(CC0), and Tauri's own plugins (MIT/Apache-2.0). Calls and transcription add
[OpenH264](https://github.com/cisco/openh264) built from source (BSD-2-Clause; H.264 itself may
be under patents in some countries, which Cisco's own binaries cover and a source build does not)
and [whisper.cpp](https://github.com/ggml-org/whisper.cpp) (MIT) through whisper-rs (Unlicense).
