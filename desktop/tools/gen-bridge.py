#!/usr/bin/env python3
"""Generates the desktop app's bridge to the engine from the engine's own source.

Reads every `#[uniffi::export] impl Engine { ... }` block in rust/omnicore/src and writes:

  rust/omnicore/src/dispatch.rs         one match arm per engine method (JSON args -> call -> JSON),
                                        used by the desktop shell and by a paired PC calling the phone
  desktop/src/lib/engine/api.gen.ts     one typed TypeScript function per engine method

Run it after changing the engine's API (tools/gen-bridge.py from desktop/, or `npm run gen`).
Methods that take or return raw bytes (call audio and video frames) stay on the Rust side:
the desktop shell drives them itself (see src-tauri/src/calls.rs).
"""

from __future__ import annotations

import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SRC = ROOT / "rust" / "omnicore" / "src"
OUT_RS = ROOT / "rust" / "omnicore" / "src" / "dispatch.rs"
OUT_TS = ROOT / "desktop" / "src" / "lib" / "engine" / "api.gen.ts"

# Methods the shell handles itself (constructor, byte streams).
SKIP = {"open"}

RS_ARG = {
    "String": ("str_arg", "string"),
    "bool": ("bool_arg", "boolean"),
    "i64": ("i64_arg", "number"),
    "i32": ("i64_arg", "number"),
    "u32": ("u32_arg", "number"),
    "u64": ("u64_arg", "number"),
    "f64": ("f64_arg", "number"),
}

RET_TS = {
    "()": "void",
    "String": "string",
    "bool": "boolean",
    "i64": "number",
    "u32": "number",
    "u64": "number",
    "f64": "number",
}


# Words a TypeScript module can't use as a parameter name (strict mode): such an argument gets
# a trailing underscore on the TypeScript side; its JSON key stays the engine's.
TS_RESERVED = {"private", "public", "protected", "package", "interface", "implements", "let", "static", "yield",
               "default", "delete", "new", "function", "class", "enum", "export", "import", "in", "case", "this"}


def ts_arg(n: str) -> str:
    c = camel(n)
    return c + "_" if c in TS_RESERVED else c


def camel(s: str) -> str:
    head, *rest = s.split("_")
    return head + "".join(w[:1].upper() + w[1:] for w in rest)


def impl_blocks(text: str):
    """Yields the bodies of `#[uniffi::export] impl Engine { ... }` blocks."""
    for m in re.finditer(r"#\[uniffi::export\]\s*impl\s+Engine\s*\{", text):
        i = m.end()
        depth = 1
        j = i
        while depth and j < len(text):
            c = text[j]
            if c == "{":
                depth += 1
            elif c == "}":
                depth -= 1
            j += 1
        yield text[i : j - 1]


def methods(body: str):
    """Top-level `pub fn` of an impl body, with their doc comments."""
    lines = body.split("\n")
    docs: list[str] = []
    i = 0
    while i < len(lines):
        line = lines[i]
        if line.startswith("    ///"):
            docs.append(line[7:].strip())
        elif line.startswith("    #[uniffi::constructor"):
            docs.append("@constructor")
        elif line.startswith("    pub fn "):
            sig = line.strip()
            while "{" not in sig and i + 1 < len(lines):
                i += 1
                sig += " " + lines[i].strip()
            sig = sig.split("{")[0].strip()
            yield sig, docs
            docs = []
        elif line.strip() and not line.startswith("    #["):
            if not line.startswith("     "):
                docs = []
        i += 1


SIG = re.compile(r"pub fn (\w+)\s*\((.*?)\)\s*(?:->\s*(.+))?$")


def parse(sig: str):
    m = SIG.match(sig)
    if not m:
        return None
    name, args, ret = m.group(1), m.group(2), (m.group(3) or "()").strip()
    params = []
    for a in [x.strip() for x in args.split(",") if x.strip()]:
        if a in ("&self", "self"):
            continue
        a = a.removeprefix("mut ").strip()
        pname, ptype = [x.strip() for x in a.split(":", 1)]
        params.append((pname, ptype))
    return name, params, ret


def ret_kind(ret: str):
    """(is_result, inner type)"""
    m = re.fullmatch(r"R<(.+)>", ret) or re.fullmatch(r"Result<(.+?),\s*EngineError>", ret)
    if m:
        return True, m.group(1).strip()
    return False, ret


def main() -> int:
    found = []
    seen = set()
    for path in sorted(SRC.glob("*.rs")):
        text = path.read_text()
        for body in impl_blocks(text):
            for sig, docs in methods(body):
                p = parse(sig)
                if not p:
                    print(f"warning: can't parse {sig!r} ({path.name})", file=sys.stderr)
                    continue
                name, params, ret = p
                if name in SKIP or "@constructor" in docs or name in seen:
                    continue
                is_result, inner = ret_kind(ret)
                if any(t not in RS_ARG for _, t in params) or inner not in RET_TS:
                    # Bytes in or out: driven from Rust (calls).
                    continue
                seen.add(name)
                found.append((name, params, is_result, inner, [d for d in docs if d != "@constructor"], path.name))

    found.sort(key=lambda f: f[0])

    rs = [
        "// Generated by desktop/tools/gen-bridge.py from rust/omnicore/src. Do not edit.",
        "// One arm per engine method: arguments by their Rust names in a JSON object.",
        "",
        "use serde_json::{Value, json};",
        "",
        "use crate::Engine;",
        "use crate::dispatch_args::*;",
        "",
        "/// Every method the apps can call, by name.",
        f"pub const METHODS: [&str; {len(found)}] = [",
        *[f'    "{f[0]}",' for f in found],
        "];",
        "",
        "#[allow(clippy::unit_arg)]",
        "pub fn dispatch(engine: &Engine, method: &str, args: &Value) -> Result<Value, String> {",
        "    // A computer paired with the phone: calls about the chats the phone runs go to it.",
        "    if let Some(r) = engine.link_route(method, args) {",
        "        return r;",
        "    }",
        "    match method {",
    ]
    for name, params, is_result, inner, _docs, _file in found:
        call_args = ", ".join(f'{RS_ARG[t][0]}(args, "{n}")?' for n, t in params)
        call = f"engine.{name}({call_args})"
        if is_result:
            call += ".map_err(|e| e.to_string())?"
        rs.append(f'        "{name}" => Ok(json!({call})),')
    rs += [
        '        _ => Err(format!("unknown engine method: {method}")),',
        "    }",
        "}",
        "",
    ]
    OUT_RS.parent.mkdir(parents=True, exist_ok=True)
    OUT_RS.write_text("\n".join(rs))

    ts = [
        "// Generated by desktop/tools/gen-bridge.py from rust/omnicore/src. Do not edit.",
        "// The engine's API, one function per method, as the engine names and types it.",
        "// Most return JSON in a string: models.ts parses it into typed objects.",
        "",
        'import { call } from "./transport";',
        "",
    ]
    for name, params, _is_result, inner, docs, file in found:
        ts_params = ", ".join(f"{ts_arg(n)}: {RS_ARG[t][1]}" for n, t in params)
        obj = ", ".join(f"{n}: {ts_arg(n)}" if ts_arg(n) != n else n for n, _ in params)
        doc = " ".join(docs).replace("*/", "* /")
        if doc:
            ts.append(f"/** {doc} ({file}) */")
        ts.append(
            f"export const {camel(name)} = ({ts_params}): Promise<{RET_TS[inner]}> => call(\"{name}\", {{ {obj} }});"
            if obj
            else f"export const {camel(name)} = (): Promise<{RET_TS[inner]}> => call(\"{name}\", {{}});"
        )
    ts.append("")
    OUT_TS.parent.mkdir(parents=True, exist_ok=True)
    OUT_TS.write_text("\n".join(ts))
    print(f"{len(found)} engine methods -> {OUT_RS.relative_to(ROOT)}, {OUT_TS.relative_to(ROOT)}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
