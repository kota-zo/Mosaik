#!/usr/bin/env python3
"""Makes src/lib/i18n.gen.ts: the desktop's texts in French, German, Spanish, Italian and
Portuguese.

The texts are found in the interface's code: every `t("…")` and `tk("…")`, the French table's
keys (src/lib/i18n.ts), any other string of the code the Android app translates (labels kept in
lists), the texts the engine writes listed in the Android app's EngineTexts.kt (notices, kinds of
messages, errors; its templates also go out as `engineTemplates`, for util/said.ts), and every
key of tools/i18n-desktop.json (the desktop shell's own errors). Each one is looked up in the Android app's tables
(android/…/I18nXx.kt, where `%1$s` is the desktop's `%1`), then in tools/i18n-desktop.json, the
desktop's own texts. What is still missing is listed (`--check` fails on it), so a new text
gets its translations in the JSON file.

    python3 tools/gen-i18n.py            # writes the file, lists what is missing
    python3 tools/gen-i18n.py --check    # fails when a text has no translation
"""

import json
import re
import sys
from pathlib import Path

DESKTOP = Path(__file__).resolve().parent.parent
ROOT = DESKTOP.parent
SRC = DESKTOP / "src"
ANDROID = ROOT / "android/app/src/main/java/app/omnichat"
EXTRA = DESKTOP / "tools/i18n-desktop.json"
OUT = SRC / "lib/i18n.gen.ts"
LANGS = ["fr", "de", "es", "it", "pt"]
SKIP = {"i18n.gen.ts", "api.gen.ts", "mock.ts"}

STR = r'"((?:[^"\\\n]|\\.)*)"'


def unescape_js(s: str) -> str:
    return json.loads('"' + s + '"')


def unescape_kt(s: str) -> str:
    s = s.replace("\\$", "$")
    s = re.sub(r"%(\d)\$[sd]", r"%\1", s)
    return json.loads('"' + s.replace("\\'", "'") + '"')


def android_table(lang: str) -> dict:
    f = ANDROID / f"I18n{lang.capitalize()}.kt"
    out = {}
    for m in re.finditer(STR + r"\s+to\s+" + STR, f.read_text(encoding="utf-8")):
        try:
            out[unescape_kt(m.group(1))] = unescape_kt(m.group(2))
        except json.JSONDecodeError:
            pass
    return out


def french_table() -> dict:
    """The hand-written French table of i18n.ts."""
    text = (SRC / "lib/i18n.ts").read_text(encoding="utf-8")
    body = text[text.index("const fr"): text.index("\n};", text.index("const fr"))]
    return {unescape_js(a): unescape_js(b) for a, b in re.findall(STR + r"\s*:\s*" + STR, body)}


def engine_texts() -> tuple:
    """EngineTexts.kt's lists: every text (Android form, `%1$s`), and the templates."""
    text = (ANDROID / "EngineTexts.kt").read_text(encoding="utf-8")
    lists = {}
    for name in ("messages", "errors", "templates"):
        m = re.search(r"val " + name + r" = listOf\(([\s\S]*?)\n    \)", text)
        lists[name] = [json.loads('"' + s.replace("\\$", "$") + '"') for s in re.findall(STR, m.group(1))] if m else []
    return lists["messages"] + lists["errors"] + lists["templates"], lists["templates"]


def engine_ui() -> set:
    """The engine's texts for the login screens (steps' instructions, fields' names and
    descriptions…), written in rust/omnicore as JSON fields."""
    out = set()
    for p in (ROOT / "rust/omnicore/src").rglob("*.rs"):
        text = p.read_text(encoding="utf-8")
        cut = text.find("#[cfg(test)]")
        for m in re.finditer(r'"(?:instructions|name|description|label|title|button|hint)":\s*' + STR, text[:cut] if cut > 0 else text):
            try:
                out.add(json.loads('"' + m.group(1) + '"'))
            except json.JSONDecodeError:
                pass
    return out


def code_files():
    for p in sorted(SRC.rglob("*")):
        if p.suffix in (".ts", ".svelte") and p.name not in SKIP:
            yield p


def main() -> int:
    check = "--check" in sys.argv
    tables = {l: android_table(l) for l in LANGS}
    fr_hand = french_table()
    extra = json.loads(EXTRA.read_text(encoding="utf-8")) if EXTRA.exists() else {}

    marked, literals = set(), set()
    for p in code_files():
        text = p.read_text(encoding="utf-8")
        if p.name == "i18n.ts":
            continue
        for m in re.finditer(r"\btk?\(\s*" + STR, text):
            marked.add(unescape_js(m.group(1)))
        for m in re.finditer(STR, text):
            try:
                literals.add(unescape_js(m.group(1)))
            except json.JSONDecodeError:
                pass
    known_android = set(tables["fr"])
    engine, templates = engine_texts()
    to_desktop = lambda s: re.sub(r"%(\d)\$[sd]", r"%\1", s)
    keys = marked | set(fr_hand) | (literals & known_android) | {to_desktop(s) for s in engine} | set(extra)
    keys |= {to_desktop(s) for s in engine_ui()} & {to_desktop(s) for s in known_android}
    keys = {k for k in keys if k.strip() and re.search(r"[A-Za-z]", k)}

    out = {l: {} for l in LANGS}
    missing = {l: [] for l in LANGS}
    for k in sorted(keys):
        for l in LANGS:
            if l == "fr" and k in fr_hand:
                continue  # the hand-written table has it
            v = (extra.get(k) or {}).get(l) or tables[l].get(k)
            if v is None:
                missing[l].append(k)
            elif v != k or l != "fr":
                out[l][k] = v

    lines = [
        "// Generated by desktop/tools/gen-i18n.py from the Android app's tables and",
        "// tools/i18n-desktop.json. Do not edit: run `npm run i18n`.",
        "",
        "export const generated: Record<string, Record<string, string>> = {",
    ]
    for l in LANGS:
        lines.append(f"  {l}: {{")
        for k in sorted(out[l]):
            lines.append(f"    {json.dumps(k, ensure_ascii=False)}: {json.dumps(out[l][k], ensure_ascii=False)},")
        lines.append("  },")
    lines.append("};")
    lines.append("")
    lines.append("/** The engine's texts with parts that change (EngineTexts.kt), as the tables' keys. */")
    lines.append("export const engineTemplates: string[] = [")
    for tpl in templates:
        lines.append(f"  {json.dumps(tpl, ensure_ascii=False)},")
    lines.append("];")
    OUT.write_text("\n".join(lines) + "\n", encoding="utf-8")

    # A translation keeps its key's %1, %2…: otherwise a name or a number goes missing.
    wrong = []
    for l in LANGS:
        for k, v in {**out[l], **({k: v for k, v in fr_hand.items()} if l == "fr" else {})}.items():
            if sorted(re.findall(r"%\d", k)) != sorted(re.findall(r"%\d", v)):
                wrong.append(f"{l}: {k!r} -> {v!r}")
    for w in wrong:
        print("  placeholders differ:", w)

    total = sum(len(v) for v in missing.values()) + len(wrong)
    print(f"{len(keys)} texts; written {OUT.relative_to(ROOT)}")
    for l in LANGS:
        if missing[l]:
            print(f"  {l}: {len(missing[l])} missing")
    if "--list" in sys.argv:
        union = sorted(set().union(*missing.values()))
        print(json.dumps(union, ensure_ascii=False, indent=1))
    return 1 if check and total else 0


if __name__ == "__main__":
    sys.exit(main())
