#!/bin/sh
# Builds the published Mosaik APK: Rust engine only (no Go, no Signal, no AGPL code), premium
# on, ID chat.mosaik, signed with the release key. Output: dist/mosaik-<version>.apk.
#
# Needs (never committed): lab/secrets/telegram-app.env, premium.env, release.env,
# release-signing.properties and mosaik-release.jks. Keep a copy of the key and its
# password elsewhere: without them, no update of the published app can ever be installed.
set -e
root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"
for f in telegram-app.env premium.env release.env release-signing.properties mosaik-release.jks; do
  [ -f "lab/secrets/$f" ] || { echo "missing lab/secrets/$f" >&2; exit 1; }
done
# Licences of every shipped crate (fails on one outside the allowed list).
PATH="$HOME/.cargo/bin:$PATH" python3 tools/rust-notices.py android/app/src/rust/assets/THIRD_PARTY_NOTICES.txt
PREMIUM=1 RELEASE=1 OMNICORE_ABIS="arm64-v8a" sh tools/build-omnicore.sh
cd android
flock /tmp/omnichat-gradle.lock ./gradlew --no-daemon --max-workers=2 assembleRelease -Prelease=true
cd "$root"
version=$(sed -n 's/.*versionName = if (publishBuild) "\([^"]*\)".*/\1/p' android/app/build.gradle.kts)
mkdir -p dist
apk=android/app/build/outputs/apk/release/app-release.apk

# Last checks before the APK leaves this machine: signed with the release key (the certificate
# premium expects), not debuggable, and none of the permissions that make Play Protect block a
# sideloaded app (READ_SMS/RECEIVE_SMS, notification listener, accessibility).
bt="${ANDROID_HOME:-$HOME/android-sdk}/build-tools"
bt="$bt/$(ls "$bt" | sort -V | tail -1)"
want=$(sed -n 's/^PREMIUM_CERT_SHA256=//p' lab/secrets/release.env | tr -d ' :"' | tr 'A-F' 'a-f')
got=$("$bt/apksigner" verify --print-certs "$apk" | sed -n 's/^Signer #1 certificate SHA-256 digest: //p')
[ -n "$want" ] && [ "$got" = "$want" ] || { echo "refused: the APK is not signed with the release key ($got)" >&2; exit 1; }
[ "$("$bt/apksigner" verify --print-certs "$apk" | grep -o '^Signer #[0-9]*' | sort -u | wc -l)" = 1 ] || { echo "refused: more than one signer" >&2; exit 1; }
if "$bt/aapt2" dump badging "$apk" | grep -q "application-debuggable"; then
  echo "refused: the APK is debuggable" >&2; exit 1
fi
if "$bt/aapt2" dump permissions "$apk" | grep -E "android\.permission\.(READ_SMS|RECEIVE_SMS|SEND_SMS|RECEIVE_MMS|RECEIVE_WAP_PUSH|BIND_NOTIFICATION_LISTENER_SERVICE|BIND_ACCESSIBILITY_SERVICE|READ_CALL_LOG|PROCESS_OUTGOING_CALLS)"; then
  echo "refused: a permission that Play Protect blocks outside the Play Store" >&2; exit 1
fi
if "$bt/aapt2" dump xmltree --file AndroidManifest.xml "$apk" | grep -qE "BIND_(NOTIFICATION_LISTENER|ACCESSIBILITY)_SERVICE"; then
  echo "refused: a notification listener or accessibility service is declared" >&2; exit 1
fi

# The publisher's name, address and personal e-mail are in no file of the app (see the release
# checklist): an APK that has them anywhere is refused (patterns in lab/identity-patterns.txt).
if [ -s lab/identity-patterns.txt ]; then
  ids=$(mktemp); grep -v '^[[:space:]]*\(#\|$\)' lab/identity-patterns.txt > "$ids"
  if unzip -p "$apk" | grep -aqiF -f "$ids"; then rm -f "$ids"; echo "refused: the publisher's identity is in the APK" >&2; exit 1; fi
  rm -f "$ids"
fi
cp "$apk" "dist/mosaik-$version.apk"
sha256sum "dist/mosaik-$version.apk"
echo "Built dist/mosaik-$version.apk (chat.mosaik). The next test build (without -Prelease) rebuilds the engine for the test app."
