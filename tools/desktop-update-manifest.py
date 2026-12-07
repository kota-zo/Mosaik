#!/usr/bin/env python3
"""Writes latest.json, the desktop app's update manifest, attached to the GitHub release next to
the installers (desktop/src-tauri/src/updater.rs looks for it there).

    tools/desktop-update-manifest.py --tag v1.0.0 --out dist/latest.json BUNDLE_DIR...

BUNDLE_DIR: the `bundle` folders tools/build-desktop.sh made, with each installer's signature
(`.sig`, written when TAURI_SIGNING_PRIVATE_KEY was set). With an existing --out file, its
platforms are kept and the new ones added: build Linux, then Windows, into the same file.
The installers must be attached to the release under the same file names.
Fails when the tag isn't the app's version or an installer has no signature."""
import argparse, datetime, glob, json, os, re, sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
REPO = "kota-zo/Mosaik"

# Installer file → the updater's platform keys (`{os}-{arch}-{installer}`, and `{os}-{arch}`
# for the installer an unknown install gets).
KINDS = [
    (r"\.AppImage$", ["linux-{arch}-appimage", "linux-{arch}"]),
    (r"\.deb$", ["linux-{arch}-deb"]),
    (r"\.rpm$", ["linux-{arch}-rpm"]),
    (r"-setup\.exe$", ["windows-{arch}-nsis", "windows-{arch}"]),
    (r"\.msi$", ["windows-{arch}-msi"]),
]


def arch_of(name):
    n = name.lower()
    if re.search(r"aarch64|arm64", n):
        return "aarch64"
    if re.search(r"x86_64|amd64|x64", n):
        return "x86_64"
    sys.exit(f"{name}: which processor is it for?")


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--tag", required=True)
    ap.add_argument("--out", required=True)
    ap.add_argument("--notes", default="", help="the release notes shown with the update")
    ap.add_argument("dirs", nargs="+")
    a = ap.parse_args()

    version = json.load(open(os.path.join(ROOT, "desktop/src-tauri/tauri.conf.json"), encoding="utf-8"))["version"]
    if a.tag.lstrip("vV") != version:
        sys.exit(f"tag {a.tag} isn't the app's version {version} (desktop/src-tauri/tauri.conf.json)")

    manifest = {"version": version, "notes": a.notes, "pub_date": "", "platforms": {}}
    if os.path.exists(a.out):
        old = json.load(open(a.out, encoding="utf-8"))
        if old.get("version") == version:
            manifest["platforms"] = old.get("platforms", {})
            manifest["notes"] = a.notes or old.get("notes", "")
    manifest["pub_date"] = datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")

    found = 0
    for d in a.dirs:
        for path in sorted(glob.glob(os.path.join(d, "**", "*"), recursive=True)):
            name = os.path.basename(path)
            for pattern, keys in KINDS:
                if not re.search(pattern, name) or version not in name:
                    continue
                if not os.path.exists(path + ".sig"):
                    sys.exit(f"{path} has no signature: build with TAURI_SIGNING_PRIVATE_KEY set")
                entry = {
                    "url": f"https://github.com/{REPO}/releases/download/{a.tag}/{name}",
                    "signature": open(path + ".sig", encoding="utf-8").read().strip(),
                }
                for k in keys:
                    manifest["platforms"][k.format(arch=arch_of(name))] = entry
                found += 1
    if not found:
        sys.exit("no signed installer found")
    os.makedirs(os.path.dirname(os.path.abspath(a.out)), exist_ok=True)
    with open(a.out, "w", encoding="utf-8") as w:
        json.dump(manifest, w, indent=2)
        w.write("\n")
    print(f"{found} installers -> {a.out}: {', '.join(sorted(manifest['platforms']))}")


if __name__ == "__main__":
    main()
