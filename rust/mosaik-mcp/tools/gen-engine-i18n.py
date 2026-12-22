#!/usr/bin/env python3
"""The engine's sign-in texts (instructions, field names, method names) in the five other
languages, taken from the desktop app's tables: src/engine_i18n.json. Run after either changes."""
import json, re, pathlib
root = pathlib.Path(__file__).resolve().parents[3]
src = (root / "desktop/src/lib/i18n.gen.ts").read_text()
body = src[src.index("export const generated"):src.index("export const engineTemplates")]
body = body[body.index("{"):body.rindex("}") + 1]
# The TS object as JSON: trailing commas dropped.
body = re.sub(r"^(\s*)([a-z]{2}): \{", lambda m: f'{m[1]}"{m[2]}": {{', body, flags=re.M)
table = json.loads(re.sub(r",(\s*[}\]])", r"\1", body))
eng = "".join(p.read_text() for p in (root / "rust/omnicore/src").rglob("*.rs"))
# Strings of the sign-in steps only: those the engine writes as instructions, names or descriptions.
literals = set(re.findall(r'"(?:instructions|name|description|title)":\s*(?:if [^{]*\{\s*)?"((?:[^"\\]|\\.)*)"', eng))
literals |= set(re.findall(r'else\s*\{?\s*"((?:[^"\\]|\\.)*)"', eng))
literals |= set(re.findall(r'else if [^{]*\{\s*"((?:[^"\\]|\\.)*)"', eng))
literals |= set(re.findall(r'(?:pin|code|captcha)_step\([^,]+,\s*"((?:[^"\\]|\\.)*)"', eng))
literals |= {"Session cookies", "Phone number", "Code", "Password", "Username, email or phone number"}
out = {lang: {k: v for k, v in sorted(t.items()) if k in literals} for lang, t in table.items() if lang in ("fr", "de", "es", "it", "pt")}
(root / "rust/mosaik-mcp/src/engine_i18n.json").write_text(json.dumps(out, ensure_ascii=False, indent=0, sort_keys=True) + "\n")
print({l: len(v) for l, v in out.items()})
