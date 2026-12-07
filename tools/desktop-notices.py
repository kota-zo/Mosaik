#!/usr/bin/env python3
"""Writes the third-party notices of the desktop app: every Rust crate the shell ships for Linux
and Windows (the engine's included; build-time tools left out) and the npm packages of the
interface (its `dependencies`, with what they need, and Svelte, compiled into the page), grouped
by identical licence text. The result is bundled with the app and shown in Settings › About.

Usage: tools/desktop-notices.py [output file]   (default desktop/src-tauri/THIRD_PARTY_NOTICES.txt;
run with the cargo of ~/.cargo on PATH, after `npm ci` in desktop/)
Fails when a shipped crate or package has a licence outside the allowed list (the same list as
tools/rust-notices.py: no GPL, AGPL or LGPL)."""
import collections, glob, hashlib, importlib.util, json, os, subprocess, sys

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
DESKTOP = os.path.join(ROOT, "desktop")
TARGETS = ["x86_64-unknown-linux-gnu", "x86_64-pc-windows-msvc"]
# Our own code, under Mosaik's licence.
OWN = {"mosaik-desktop", "omnicore"}
# npm packages compiled into the page though they are build tools for the rest.
BUNDLED_DEV = ["svelte"]

sys.dont_write_bytecode = True
_spec = importlib.util.spec_from_file_location("rust_notices", os.path.join(HERE, "rust-notices.py"))
rn = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(rn)


def licence_texts(d, lic):
    texts = []
    for f in sorted(set(glob.glob(os.path.join(d, "LICEN[CS]E*")) + glob.glob(os.path.join(d, "licen[cs]e*"))
                        + glob.glob(os.path.join(d, "COPYING*")) + glob.glob(os.path.join(d, "NOTICE*")))):
        if os.path.isfile(f):
            texts.append(open(f, encoding="utf-8", errors="replace").read().strip())
    return "\n\n".join(texts) or f"Licensed under {lic}. See https://spdx.org/licenses/ for the licence text."


def crates():
    """(name, version, licence, repository, directory) of every crate the shell ships."""
    args = ["cargo", "metadata", "--format-version", "1", "--offline"]
    for t in TARGETS:
        args += ["--filter-platform", t]
    meta = json.loads(subprocess.check_output(args, cwd=os.path.join(DESKTOP, "src-tauri")))
    pk = {p["id"]: p for p in meta["packages"]}
    nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
    start = next(p["id"] for p in meta["packages"] if p["name"] == "mosaik-desktop")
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
    for i in seen:
        p = pk[i]
        if p["name"] in OWN or p["name"] in rn.BUILD_ONLY or "proc-macro" in sum((t["kind"] for t in p["targets"]), []):
            continue
        yield p["name"], p["version"], p.get("license") or "", p.get("repository") or "", os.path.dirname(p["manifest_path"])


def npm_packages():
    """The same for the npm packages of the page: `dependencies`, what they need (peers too)."""
    nm = os.path.join(DESKTOP, "node_modules")
    if not os.path.isdir(nm):
        sys.exit("desktop/node_modules is missing: run `npm ci` in desktop/ first")
    root = json.load(open(os.path.join(DESKTOP, "package.json"), encoding="utf-8"))
    seen, todo = set(), list(root.get("dependencies", {})) + BUNDLED_DEV
    while todo:
        name = todo.pop()
        if name in seen:
            continue
        d = os.path.join(nm, name)
        if not os.path.isfile(os.path.join(d, "package.json")):
            continue  # an optional package for another system
        seen.add(name)
        pj = json.load(open(os.path.join(d, "package.json"), encoding="utf-8"))
        todo += list(pj.get("dependencies", {})) + list(pj.get("peerDependencies", {}))
        lic = pj.get("license") or ""
        if isinstance(lic, dict):
            lic = lic.get("type", "")
        repo = pj.get("repository") or pj.get("homepage") or ""
        if isinstance(repo, dict):
            repo = repo.get("url", "")
        yield name, pj.get("version", ""), lic, repo, d


def main(out):
    groups, bad = collections.defaultdict(list), []
    counts = collections.Counter()
    for kind, items in (("crate", crates()), ("npm", npm_packages())):
        for name, version, lic, repo, d in items:
            counts[kind] += 1
            if not rn.ok(lic):
                bad.append(f"{kind} {name} {version}: {lic or 'no licence field'}")
            body = licence_texts(d, lic)
            groups[hashlib.sha256(body.encode()).hexdigest()].append((name, version, lic, repo, body))
    if bad:
        sys.exit("licences to check:\n" + "\n".join(sorted(bad)))
    with open(out, "w", encoding="utf-8") as w:
        w.write("Mosaik includes the following third-party software. Each is used under the licence\n"
                "given, and its source code is available from the address listed.\n\n")
        w.write("=" * 80 + "\nSource code adapted in the Rust core\n" + "=" * 80 + "\n")
        for name, lic, url in rn.PORTED:
            w.write(f"{name}: {lic}, {url}\n")
        w.write("These files stay under the Mozilla Public License 2.0 (https://mozilla.org/MPL/2.0/);\n"
                "their source code is available on request.\n")
        w.write("\n" + "=" * 80 + "\nIncluded in the engine's source\n" + "=" * 80 + "\n")
        for name, lic, url in rn.INCLUDED:
            w.write(f"{name}: {lic}, {url}\n")
        w.write("\nThe Rust crates and the npm packages of the interface follow, grouped by licence text.\n\n")
        for items in sorted(groups.values(), key=lambda g: (-len(g), g[0][0])):
            w.write("=" * 80 + "\n")
            for name, version, lic, repo, _ in sorted(items):
                w.write(f"{name} {version} ({lic}){' ' + repo if repo else ''}\n")
            w.write("=" * 80 + "\n\n" + items[0][4] + "\n\n")
    print(f"{counts['crate']} crates, {counts['npm']} npm packages, {len(groups)} licence texts -> {out}")


if __name__ == "__main__":
    main(sys.argv[1] if len(sys.argv) > 1 else os.path.join(DESKTOP, "src-tauri", "THIRD_PARTY_NOTICES.txt"))
