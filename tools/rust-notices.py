#!/usr/bin/env python3
"""Writes the third-party notices of the Rust build: every crate omnicore ships (build-time
tools left out), grouped by identical licence text, plus the Android libraries.

Usage: tools/rust-notices.py <output file>   (run with the cargo of ~/.cargo on PATH)
Fails when a shipped crate has a licence outside the allowed list."""
import collections, glob, hashlib, json, os, subprocess, sys

ALLOWED = {"MIT", "Apache-2.0", "BSD-2-Clause", "BSD-3-Clause", "ISC", "Zlib", "Unicode-3.0", "Unlicense",
           "MPL-2.0", "0BSD", "MIT-0", "BSL-1.0", "CDLA-Permissive-2.0", "Apache-2.0 WITH LLVM-exception"}
# Build-time only: code generators and macros that run on the build machine.
BUILD_ONLY = {"uniffi_bindgen", "uniffi_udl", "uniffi_pipeline", "uniffi_meta", "uniffi_macros", "uniffi_internal_macros"}

ANDROID = [
    ("AndroidX (core, activity, lifecycle, Compose, Material 3)", "Apache-2.0", "https://developer.android.com/jetpack/androidx"),
    ("Lottie for Android", "Apache-2.0", "https://github.com/airbnb/lottie-android"),
    ("AndroidX Media3 (ExoPlayer)", "Apache-2.0", "https://github.com/androidx/media"),
    ("Kotlin standard library and kotlinx.coroutines", "Apache-2.0", "https://github.com/JetBrains/kotlin"),
    ("JNA, Java Native Access (used under Apache-2.0)", "Apache-2.0", "https://github.com/java-native-access/jna"),
]

# Source files of the Rust core adapted from other projects (each keeps its licence header).
PORTED = [
    ("whatsmeow, Messenger encrypted-chat message layers and sending "
     "(rust/omnicore/src/msgr/e2ee_proto.rs, e2ee_send.rs)", "MPL-2.0", "https://github.com/tulir/whatsmeow"),
]

# Data or code copied into the engine's own source (not a crate), with its licence.
INCLUDED = [
    ("BoringSSL: the TLS of the web clients, compiled from the source the btls-sys crate carries",
     "Apache-2.0, Copyright Google LLC and the OpenSSL Project Authors", "https://boringssl.googlesource.com/boringssl"),
    ("SQLCipher: the encrypted databases, compiled from the source the sqlcipher-src crate carries "
     "(a build-time dependency of libsqlite3-sys; SQLite itself is in the public domain)",
     "BSD-3-Clause, Copyright (c) 2025, ZETETIC LLC", "https://github.com/sqlcipher/sqlcipher"),
    ("TDLib: the table of 333 emoji of Telegram's call key visualization (rust/omnicore/src/tg/call.rs)",
     "BSL-1.0, Copyright Aliaksei Levin, Arseny Smirnov 2014-2026", "https://github.com/tdlib/td"),
]

def ok(expr):
    """An SPDX expression is fine when one choice of each OR is allowed."""
    expr = expr.replace("/", " OR ").replace("(", " ").replace(")", " ")
    for alt in [a.strip() for a in expr.split(" OR ")]:
        parts = [p.strip() for p in alt.split(" AND ")]
        if all(p in ALLOWED for p in parts):
            return True
    return False

def main(out):
    root = os.path.join(os.path.dirname(__file__), "..", "rust", "omnicore")
    meta = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--format-version", "1", "--offline", "--filter-platform", "aarch64-linux-android"], cwd=root))
    pk = {p["id"]: p for p in meta["packages"]}
    nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
    start = next(p["id"] for p in meta["packages"] if p["name"] == "omnicore")
    seen, todo = set(), [start]
    while todo:
        i = todo.pop()
        if i in seen:
            continue
        seen.add(i)
        for d in nodes[i]["deps"]:
            # Normal dependencies only: build scripts and proc macros run on the build machine.
            if any(k["kind"] is None for k in d["dep_kinds"]):
                todo.append(d["pkg"])
    groups, bad = collections.defaultdict(list), []
    for i in seen:
        p = pk[i]
        if p["name"] == "omnicore" or p["name"] in BUILD_ONLY or "proc-macro" in sum((t["kind"] for t in p["targets"]), []):
            continue
        lic = p.get("license") or ""
        if not ok(lic):
            bad.append(f'{p["name"]} {p["version"]}: {lic or "no licence field"}')
        d = os.path.dirname(p["manifest_path"])
        texts = []
        for f in sorted(glob.glob(os.path.join(d, "LICEN[CS]E*")) + glob.glob(os.path.join(d, "COPYING*")) + glob.glob(os.path.join(d, "NOTICE*"))):
            try:
                texts.append(open(f, encoding="utf-8", errors="replace").read().strip())
            except IsADirectoryError:
                pass
        body = "\n\n".join(texts) or f"Licensed under {lic}. See https://spdx.org/licenses/ for the licence text."
        key = hashlib.sha256(body.encode()).hexdigest()
        groups[key].append((p["name"], p["version"], lic, p.get("repository") or "", body))
    if bad:
        sys.exit("licences to check:\n" + "\n".join(sorted(bad)))
    with open(out, "w", encoding="utf-8") as w:
        w.write("Mosaik includes the following third-party software. Each is used under the licence\n"
                "given, and its source code is available from the address listed.\n\n")
        w.write("=" * 80 + "\nAndroid libraries\n" + "=" * 80 + "\n")
        for name, lic, url in ANDROID:
            w.write(f"{name}: {lic}, {url}\n")
        w.write("\n" + "=" * 80 + "\nSource code adapted in the Rust core\n" + "=" * 80 + "\n")
        for name, lic, url in PORTED:
            w.write(f"{name}: {lic}, {url}\n")
        w.write("These files stay under the Mozilla Public License 2.0 (https://mozilla.org/MPL/2.0/);\n"
                "their source code is available on request.\n")
        w.write("\n" + "=" * 80 + "\nIncluded in the engine's source\n" + "=" * 80 + "\n")
        for name, lic, url in INCLUDED:
            w.write(f"{name}: {lic}, {url}\n")
        w.write("\nThe Apache License 2.0 text is given below with the Rust crates under it.\n\n")
        for items in sorted(groups.values(), key=lambda g: (-len(g), g[0][0])):
            w.write("=" * 80 + "\n")
            for name, version, lic, repo, _ in sorted(items):
                w.write(f"{name} {version} ({lic}){' ' + repo if repo else ''}\n")
            w.write("=" * 80 + "\n\n" + items[0][4] + "\n\n")
    print(f"{sum(len(g) for g in groups.values())} crates, {len(groups)} licence texts -> {out}")

if __name__ == "__main__":
    main(sys.argv[1])
