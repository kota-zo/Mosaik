#!/bin/sh
# Builds rust/omnicore (Mosaik's engine) for Android and generates its Kotlin bindings.
#   tools/build-omnicore.sh                  arm64-v8a (phones)
#   OMNICORE_ABIS="x86_64" tools/build-omnicore.sh   emulator
# Needs Rust ≥ 1.95 with the Android targets (rustup), the NDK (ANDROID_NDK_HOME) and
# ref/whatsapp-rust (tools/fetch-refs.sh).
set -eu
root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root/rust/omnicore"
export PATH="$HOME/.cargo/bin:$PATH"
# Telegram's app API ID and hash (TELEGRAM_API_ID, TELEGRAM_API_HASH): private, never in git.
if [ -f "$root/lab/secrets/telegram-app.env" ]; then set -a; . "$root/lab/secrets/telegram-app.env"; set +a; fi
# Premium (PREMIUM_PUBLIC_KEY, PREMIUM_CERT_SHA256, LICENSE_SERVER), built in with PREMIUM=1;
# otherwise a development build (everything unlocked), still wiring LICENSE_SERVER for analytics/reports.
if [ "${PREMIUM:-}" = 1 ] && [ -f "$root/lab/secrets/premium.env" ]; then
  set -a; . "$root/lab/secrets/premium.env"; set +a
elif [ -f "$root/lab/secrets/premium.env" ]; then
  LICENSE_SERVER="$(sed -n 's/^LICENSE_SERVER=//p' "$root/lab/secrets/premium.env" | tr -d "\"'" | tail -n 1)"
  [ -n "$LICENSE_SERVER" ] && export LICENSE_SERVER
fi
# Without the premium key, a test build unlocks everything only when asked (DEV_UNLOCK=1);
# never for PREMIUM=1 or RELEASE=1 builds.
if [ "${PREMIUM:-}" != 1 ] && [ "${RELEASE:-}" != 1 ]; then
  export DEV_UNLOCK=1
else
  unset DEV_UNLOCK
fi
# The published app (RELEASE=1, tools/build-release.sh): premium checks the release key's certificate.
if [ "${RELEASE:-}" = 1 ]; then
  [ -f "$root/lab/secrets/release.env" ] || { echo "RELEASE=1 needs lab/secrets/release.env" >&2; exit 1; }
  set -a; . "$root/lab/secrets/release.env"; set +a
fi
: "${ANDROID_NDK_HOME:=$(ls -d "$HOME"/android-sdk/ndk/* | sort -V | tail -1)}"
export ANDROID_NDK_HOME
ndk_bin="$ANDROID_NDK_HOME/toolchains/llvm/prebuilt/linux-x86_64/bin"
jni="$root/android/app/src/main/jniLibs"
for abi in ${OMNICORE_ABIS:-arm64-v8a x86_64}; do
	case "$abi" in
	arm64-v8a) target=aarch64-linux-android ;;
	x86_64) target=x86_64-linux-android ;;
	*) echo "unknown ABI $abi" >&2; exit 1 ;;
	esac
	clang="$ndk_bin/${target}29-clang"
	upper=$(echo "$target" | tr 'a-z-' 'A-Z_')
	# whisper.cpp (voice messages to text, phones only). It uses the dot product instructions, which
	# the engine looks for before running it.
	set --
	if [ "$abi" = arm64-v8a ]; then
		set -- "CMAKE_TOOLCHAIN_FILE=$root/tools/android-arm64.cmake" GGML_NATIVE=OFF "GGML_CPU_ARM_ARCH=armv8.2-a+dotprod+fp16" \
			WHISPER_DONT_GENERATE_BINDINGS=1 WHISPER_BUILD_EXAMPLES=OFF WHISPER_BUILD_TESTS=OFF \
			"CXX_aarch64_linux_android=$clang++"
	fi
	env "$@" "CARGO_TARGET_${upper}_LINKER=$clang" "CC_$(echo "$target" | tr '-' '_')=$clang" \
		"AR_$(echo "$target" | tr '-' '_')=$ndk_bin/llvm-ar" \
		cargo build --release --lib --target "$target"
	mkdir -p "$jni/$abi"
	cp "${CARGO_TARGET_DIR:-target}/$target/release/libomnicore.so" "$jni/$abi/libomnicore.so"
	# The published APK's Gradle build checks this stamp: an engine built without RELEASE=1 and
	# PREMIUM=1 (everything unlocked) can never be signed with the release key by mistake.
	if [ "${RELEASE:-}" = 1 ] && [ "${PREMIUM:-}" = 1 ]; then
		sha256sum "$jni/$abi/libomnicore.so" | cut -d' ' -f1 > "$jni/$abi/libomnicore.release-sha256"
	else
		rm -f "$jni/$abi/libomnicore.release-sha256"
	fi
	if [ "$abi" = arm64-v8a ]; then
		"$ndk_bin/llvm-strip" --strip-unneeded -o "$jni/$abi/libc++_shared.so" \
			"$ANDROID_NDK_HOME/toolchains/llvm/prebuilt/linux-x86_64/sysroot/usr/lib/aarch64-linux-android/libc++_shared.so"
	fi
done
# Kotlin bindings (package app.omnichat.rs), from the metadata of an unstripped host build
# (the Android libraries are stripped).
cargo build -q --lib
cargo run -q --features bindgen --bin uniffi-bindgen -- generate --library "${CARGO_TARGET_DIR:-target}/debug/libomnicore.so" --language kotlin \
	--out-dir "$root/android/app/src/main/java" --no-format
ls -la "$jni"/*/libomnicore.so
