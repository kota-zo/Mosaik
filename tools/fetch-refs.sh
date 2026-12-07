#!/usr/bin/env bash
# Fetches the one source dependency the Rust engine builds against, whatsapp-rust (MIT), into
# ref/ at the exact commit listed in ref-versions.txt (rust/omnicore/Cargo.toml points there).
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
mkdir -p "$root/ref"
while read -r name url commit _; do
  # A Windows checkout may end the lines with CR: never part of a name, address or commit.
  name=${name%$'\r'}; url=${url%$'\r'}; commit=${commit%$'\r'}
  [ -n "${name:-}" ] && [ "${name#\#}" = "$name" ] || continue
  # Lines without an address only note a reference read as a spec (nothing builds against it).
  case "$url" in https://*) ;; *) continue ;; esac
  dir="$root/ref/$name"
  if [ ! -d "$dir/.git" ]; then git clone --quiet --filter=blob:none "$url" "$dir"; fi
  git -C "$dir" cat-file -e "$commit^{commit}" 2>/dev/null || git -C "$dir" fetch --quiet origin "$commit"
  git -C "$dir" -c advice.detachedHead=false checkout --quiet --force "$commit"
  echo "$name $(git -C "$dir" log -1 --format='%h %cs')"
done < "$root/ref-versions.txt"
