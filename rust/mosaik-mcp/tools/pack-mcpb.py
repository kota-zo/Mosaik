#!/usr/bin/env python3
"""Packs mosaik-mcp as an MCP Bundle (.mcpb) for Claude Desktop: one file, double-click to install.

    cargo build --release && python3 tools/pack-mcpb.py [binary] [out.mcpb]

The bundle holds the binary of the platform it is built on (one bundle per platform)."""
import json, os, re, sys, zipfile

here = os.path.dirname(os.path.abspath(__file__))
root = os.path.dirname(here)
exe = ".exe" if os.name == "nt" else ""
binary = sys.argv[1] if len(sys.argv) > 1 else os.path.join(root, "target", "release", "mosaik-mcp" + exe)
version = re.search(r'^version = "([^"]+)"', open(os.path.join(root, "Cargo.toml")).read(), re.M).group(1)
plat = {"linux": "linux", "darwin": "darwin", "win32": "win32"}.get(sys.platform, sys.platform)
out = sys.argv[2] if len(sys.argv) > 2 else os.path.join(root, "target", f"mosaik-mcp-{version}-{plat}.mcpb")

manifest = json.load(open(os.path.join(root, "packaging", "mcpb", "manifest.json")))
manifest["version"] = version
manifest["compatibility"]["platforms"] = [plat]
# The program's name on this system (mosaik-mcp.exe on Windows), wherever the manifest names it.
manifest["server"]["entry_point"] = "server/mosaik-mcp" + exe
manifest["server"]["mcp_config"]["command"] = "${__dirname}/server/mosaik-mcp" + exe
if not os.path.isfile(binary):
    sys.exit(f"no binary at {binary}: cargo build --release first")

with zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED) as z:
    z.writestr("manifest.json", json.dumps(manifest, indent=2, ensure_ascii=False))
    info = zipfile.ZipInfo("server/mosaik-mcp" + exe)
    info.external_attr = 0o755 << 16
    info.compress_type = zipfile.ZIP_DEFLATED
    z.writestr(info, open(binary, "rb").read())
    icon = os.path.join(root, "packaging", "mcpb", "icon.png")
    if os.path.isfile(icon):
        z.write(icon, "icon.png")
print(out)
