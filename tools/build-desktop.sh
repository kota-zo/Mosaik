#!/bin/sh
# Builds the desktop app (desktop/, Tauri) with the engine linked in, and its installers.
#   tools/build-desktop.sh                     Linux: .deb, .rpm, AppImage (desktop/src-tauri/target/release/bundle)
#   MOSAIK_BUNDLES=deb tools/build-desktop.sh  only these
#   PREMIUM=1 / RELEASE=1                      as tools/build-omnicore.sh (premium.env, release.env)
#   MOSAIK_TARGET=windows tools/build-desktop.sh  from Linux: the Windows NSIS installer (.exe),
#     through cargo-xwin (cargo install cargo-xwin; apt install nsis lld llvm clang). It downloads
#     Microsoft's CRT and Windows SDK, whose licence XWIN_ACCEPT_LICENSE=1 accepts.
# On Windows, run the same steps from Git Bash (MSVC toolchain, WebView2): .msi and NSIS .exe.
#
# Signed updates (tools/desktop-update-keys.md): with TAURI_SIGNING_PRIVATE_KEY set (or in
# lab/secrets/desktop-update.env), the updater's public key (desktop/src-tauri/updater.pub) goes
# into the app, every installer gets its .sig, and dist/latest.json (the update manifest, for the
# GitHub release) is written or completed. RELEASE=1 refuses to build without the key.
# MOSAIK_RELEASE_TAG: the release's tag (default v<version>; it must be the app's version).
#
# Linux packages: the .deb, the .rpm and the AppImage are attached to the release; the AUR
# package (packaging/aur/PKGBUILD) repackages the .deb from it: after a release, set pkgver and
# sha256sums there, then `makepkg --printsrcinfo > .SRCINFO` and push to the AUR.
# THIRD_PARTY_NOTICES.txt (shown in Settings › About) is written again on every build, and the
# build stops on a licence outside the allowed list (tools/desktop-notices.py).
# Needs Rust ≥ 1.95, Node ≥ 20, ref/whatsapp-rust (tools/fetch-refs.sh) and, on Linux,
# webkit2gtk-4.1, libsoup-3.0, libayatana-appindicator3 and libasound2 (their -dev packages).
set -eu
root="$(cd "$(dirname "$0")/.." && pwd)"
export PATH="$HOME/.cargo/bin:$PATH"
# lab/secrets, here or in the main checkout (a worktree has none of its own).
secrets="$root/lab/secrets"
if [ ! -d "$secrets" ]; then
	common="$(git -C "$root" rev-parse --path-format=absolute --git-common-dir 2>/dev/null || true)"
	[ -n "$common" ] && [ -d "$(dirname "$common")/lab/secrets" ] && secrets="$(dirname "$common")/lab/secrets"
fi
# Telegram's app API ID and hash (TELEGRAM_API_ID, TELEGRAM_API_HASH): private, never in git.
if [ -f "$secrets/telegram-app.env" ]; then set -a; . "$secrets/telegram-app.env"; set +a; fi
# Premium, as on Android (the APK certificate check only applies there).
if [ "${PREMIUM:-}" = 1 ] && [ -f "$secrets/premium.env" ]; then
	set -a; . "$secrets/premium.env"; set +a
elif [ -f "$secrets/premium.env" ]; then
	LICENSE_SERVER="$(sed -n 's/^LICENSE_SERVER=//p' "$secrets/premium.env" | tr -d "\"'" | tail -n 1)"
	[ -n "$LICENSE_SERVER" ] && export LICENSE_SERVER
fi
# Without the premium key, a test build unlocks everything only when asked (DEV_UNLOCK=1).
if [ "${PREMIUM:-}" != 1 ] && [ "${RELEASE:-}" != 1 ]; then
	export DEV_UNLOCK=1
else
	unset DEV_UNLOCK
fi
if [ "${RELEASE:-}" = 1 ]; then
	# An update shows "What's new" (screens/Sheets.svelte): the version must have its lines there.
	v="$(sed -n 's/^  "version": "\([^"]*\)".*/\1/p' "$root/desktop/src-tauri/tauri.conf.json")"
	grep -Fq "version: \"$v\"" "$root/desktop/src/lib/screens/Sheets.svelte" || {
		echo "refused: version $v has no \"What's new\" in desktop/src/lib/screens/Sheets.svelte (RELEASES)" >&2
		exit 1
	}
	[ -f "$secrets/release.env" ] || { echo "RELEASE=1 needs lab/secrets/release.env" >&2; exit 1; }
	set -a; . "$secrets/release.env"; set +a
fi
# The update signing key: its private half signs the installers, its public half is built in.
if [ -f "$secrets/desktop-update.env" ]; then set -a; . "$secrets/desktop-update.env"; set +a; fi
pubkey="${TAURI_UPDATER_PUBKEY:-}"
if [ -z "$pubkey" ] && [ -f "$root/desktop/src-tauri/updater.pub" ]; then
	pubkey="$(tr -d ' \r\n' <"$root/desktop/src-tauri/updater.pub")"
fi
config=""
if [ -n "${TAURI_SIGNING_PRIVATE_KEY:-}" ]; then
	printf '%s' "$pubkey" | grep -Eq '^[A-Za-z0-9+/=]{40,}$' || {
		echo "TAURI_SIGNING_PRIVATE_KEY is set but the public key is missing: desktop/src-tauri/updater.pub (tools/desktop-update-keys.md)" >&2
		exit 1
	}
	# A path to the key file: its content, which every Tauri command reads.
	if [ -f "$TAURI_SIGNING_PRIVATE_KEY" ]; then TAURI_SIGNING_PRIVATE_KEY="$(cat "$TAURI_SIGNING_PRIVATE_KEY")"; export TAURI_SIGNING_PRIVATE_KEY; fi
	config="{\"bundle\":{\"createUpdaterArtifacts\":true},\"plugins\":{\"updater\":{\"pubkey\":\"$pubkey\"}}}"
elif [ "${RELEASE:-}" = 1 ]; then
	echo "RELEASE=1 needs TAURI_SIGNING_PRIVATE_KEY: a release is signed for the updater (tools/desktop-update-keys.md)" >&2
	exit 1
fi
cd "$root/desktop"
[ -d node_modules ] || npm ci
# The licences of everything shipped (fails on one outside the allowed list).
python3 "$root/tools/desktop-notices.py"
if [ "${MOSAIK_TARGET:-}" = windows ]; then
	# The .msi needs WiX, which only runs on Windows: NSIS only.
	export XWIN_ACCEPT_LICENSE=1
	bundle_dir="$root/desktop/src-tauri/target/x86_64-pc-windows-msvc/release/bundle"
	npm run tauri -- build --runner cargo-xwin --target x86_64-pc-windows-msvc --bundles "${MOSAIK_BUNDLES:-nsis}" ${config:+--config "$config"}
else
	case "$(uname -s)" in
	MINGW* | MSYS* | CYGWIN*)
		bundles="${MOSAIK_BUNDLES:-msi,nsis}"
		# Built on Windows, SQLCipher's build wants an OpenSSL folder named, though the engine
		# brings its own crypto (rust/omnicore/build.rs makes the empty library it links).
		export OPENSSL_LIB_DIR="${OPENSSL_LIB_DIR:-$root/rust/omnicore}" OPENSSL_INCLUDE_DIR="${OPENSSL_INCLUDE_DIR:-$root/rust/omnicore}"
		;;
	*) bundles="${MOSAIK_BUNDLES:-deb,rpm,appimage}" ;;
	esac
	bundle_dir="$root/desktop/src-tauri/target/release/bundle"
	npm run tauri -- build --bundles "$bundles" ${config:+--config "$config"}
fi
# Signed: the update manifest, with the platforms built so far for this version.
if [ -n "$config" ]; then
	version="$(sed -n 's/^  "version": "\([^"]*\)".*/\1/p' "$root/desktop/src-tauri/tauri.conf.json")"
	python3 "$root/tools/desktop-update-manifest.py" --tag "${MOSAIK_RELEASE_TAG:-v$version}" --out "$root/dist/latest.json" "$bundle_dir"
fi
