#!/usr/bin/env bash
# Builds mosaik-mcp as published: with the licence server (lab/secrets/premium.env) and the release
# settings (release.env), in the small "dist" profile, then packs it for GitHub Releases and npm:
#   dist/mosaik-mcp-<version>-<platform>.gz    (the binary, gzipped: what npx downloads)
#   dist/mosaik-mcp-<version>-<platform>.mcpb  (Claude Desktop's one-click bundle)
# Usage: tools/build-release.sh [platform]   (platform default: this machine, e.g. linux-x64)
set -euo pipefail
here=$(cd "$(dirname "$0")/.." && pwd)
root=$(cd "$here/../.." && pwd)
# The keys: lab/secrets on the author's machine, MOSAIK_SECRETS elsewhere (the CI's temp folder).
secrets="${MOSAIK_SECRETS:-$root/lab/secrets}"
[ -f "$secrets/premium.env" ] || { echo "needs $secrets/premium.env (the licence server)" >&2; exit 1; }
set -a; . "$secrets/premium.env"; [ -f "$secrets/release.env" ] && . "$secrets/release.env"; [ -f "$secrets/telegram-app.env" ] && . "$secrets/telegram-app.env"; set +a
unset DEV_UNLOCK

os=$(uname -s | tr '[:upper:]' '[:lower:]'); arch=$(uname -m)
case "$os" in linux) os=linux ;; darwin) os=darwin ;; mingw*|msys*|cygwin*) os=win32 ;; esac
case "$arch" in x86_64|amd64) arch=x64 ;; aarch64|arm64) arch=arm64 ;; esac
platform="${1:-$os-$arch}"
# cargo builds for this machine: a binary named for another platform would be the wrong one.
[ "$platform" = "$os-$arch" ] || { echo "this machine builds $os-$arch, not $platform" >&2; exit 1; }
version=$(sed -n 's/^version = "\(.*\)"/\1/p' "$here/Cargo.toml" | head -1)

cd "$here"
# A clean, reproducible build (no incremental state carried into what is published).
export CARGO_INCREMENTAL=0
# The remote MCP's relay built in (server/relay, deployed as mosaik-mcp-relay); MOSAIK_RELAY to use another.
export MOSAIK_RELAY="${MOSAIK_RELAY:-https://mosaik-mcp-relay.mosaik-app.workers.dev}"
cargo build --profile dist --locked
exe=target/dist/mosaik-mcp; [ "$os" = win32 ] && exe="$exe.exe"
mkdir -p dist
gzip -9 -c "$exe" > "dist/mosaik-mcp-$version-$platform.gz"
python3 tools/pack-mcpb.py "$exe" "dist/mosaik-mcp-$version-$platform.mcpb"
ls -l dist/ "$exe"
