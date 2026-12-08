# Desktop update signing keys

The desktop app updates itself from the public GitHub releases of `kota-zo/Mosaik`
(`desktop/src-tauri/src/updater.rs`). Every installer is signed with a private key (minisign,
through Tauri's updater); the app holds the matching public key and refuses any download whose
signature does not match. Losing the private key means installed apps can no longer be
updated in place (people would have to reinstall by hand); leaking it lets anyone who can
publish on the release page push code to every install. Keep it out of git, like the APK key.

## Once: make the key pair

On the release machine, from `desktop/` (after `npm ci`):

```sh
npm run tauri -- signer generate -w ~/mosaik/lab/secrets/desktop-update.key
```

It asks for a password (choose a strong one) and writes:

- `lab/secrets/desktop-update.key`: the private key. Never committed, never sent anywhere.
  Keep a second copy, with its password, wherever the APK signing key's copy is kept.
- `lab/secrets/desktop-update.key.pub`: the public key.

Then:

1. Copy the public key into the repository, as one line, and commit it:
   `cp lab/secrets/desktop-update.key.pub desktop/src-tauri/updater.pub`
   (it is public: it only checks signatures).
2. Create `lab/secrets/desktop-update.env` (read by `tools/build-desktop.sh`):

   ```sh
   TAURI_SIGNING_PRIVATE_KEY=/home/<user>/mosaik/lab/secrets/desktop-update.key
   TAURI_SIGNING_PRIVATE_KEY_PASSWORD=<the password>
   ```

   (`TAURI_SIGNING_PRIVATE_KEY` takes the key file's path or its content.)

`desktop/src-tauri/tauri.conf.json` keeps `plugins.updater.pubkey` empty: the build script puts
the public key in at build time, only when it signs. A build without the key (tests,
development) has no key built in and never updates itself.

## Each release

1. Set the desktop version to the release's (`desktop/src-tauri/tauri.conf.json`,
   `desktop/src-tauri/Cargo.toml`, `desktop/package.json`): the app compares it with the
   release tag, as the Android app does (a beta is offered betas and releases).
2. `RELEASE=1 tools/build-desktop.sh` (Linux: .deb, .rpm, AppImage), then
   `RELEASE=1 MOSAIK_TARGET=windows tools/build-desktop.sh` (Windows: NSIS). `RELEASE=1`
   refuses to build without the private key. Each run writes or completes `dist/latest.json`.
3. Attach to the GitHub release, under their own names: the installers, their `.sig` files in one
   `Mosaik_<version>_signatures.zip` (optional, for people who check by hand) and `dist/latest.json` (exactly that name: the app
   looks for `latest.json` among the release's files).

The app looks for updates at start and once a day (Settings › About, on by default),
downloads the installer for its system, checks the signature, and installs only when the user
clicks "Restart". It updates itself as an AppImage, as a .deb or .rpm installed by the
system's package manager, and on Windows; the AUR package is updated by pacman instead.
