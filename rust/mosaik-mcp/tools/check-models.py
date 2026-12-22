#!/usr/bin/env python3
"""Checks that each service's default models (src/providers.rs, PRESETS) still exist, asking each
service whose key is set for its list of models. A model withdrawn or closed to new keys shows
here before a user meets it. Keys are read from the usual variables and never printed.

    python3 tools/check-models.py        # exit 1 if a default model is missing, 2 if none could be checked
"""
import json, os, re, sys, urllib.request, urllib.error
from pathlib import Path

SRC = (Path(__file__).resolve().parent.parent / "src/providers.rs").read_text()
PRESET = re.compile(r'Preset \{ name: "(\w+)", base: "([^"]*)", env: "([^"]*)", stt_model: "([^"]*)", tts_model: "([^"]*)", llm_model: "([^"]*)" \}')

def get(url, headers):
    req = urllib.request.Request(url, headers={**headers, "user-agent": "mosaik-mcp-check"})
    with urllib.request.urlopen(req, timeout=30) as r:
        return json.load(r)

def models(name, base, key):
    """The model IDs the service offers this key, or None when it has no list to ask."""
    if name in ("gemini", "google"):
        out, token = [], ""
        while True:
            d = get(f"https://generativelanguage.googleapis.com/v1beta/models?pageSize=1000&pageToken={token}", {"x-goog-api-key": key})
            out += [m["name"].removeprefix("models/") for m in d.get("models", [])]
            token = d.get("nextPageToken", "")
            if not token:
                return out
    if name == "anthropic":
        return [m["id"] for m in get(f"{base}/models?limit=1000", {"x-api-key": key, "anthropic-version": "2023-06-01"})["data"]]
    if name == "elevenlabs":
        return [m["model_id"] for m in get(f"{base}/models", {"xi-api-key": key})]
    if name in ("deepgram", "azure", "cartesia", "compatible", "ollama") or not base:
        return None
    d = get(f"{base}/models", {"authorization": f"Bearer {key}"})
    return [m["id"] for m in (d["data"] if isinstance(d, dict) else d)]

missing, checked, skipped = [], 0, []
for name, base, env, stt, tts, llm in PRESET.findall(SRC):
    envs = ["GEMINI_API_KEY", "GOOGLE_API_KEY"] if name in ("gemini", "google") else [env]
    key = next((os.environ[e] for e in envs if e and os.environ.get(e, "").strip()), None)
    if not key:
        skipped.append(name)
        continue
    wanted = {m for m in (stt, tts, llm) if m}
    if name == "google":
        wanted = {llm}  # its speech goes to Google Cloud, which has no such list
    try:
        have = models(name, base, key.strip())
    except urllib.error.HTTPError as e:
        missing.append(f"{name}: the list of models answered {e.code}")
        continue
    except Exception as e:
        missing.append(f"{name}: {type(e).__name__}")
        continue
    if have is None:
        skipped.append(name)
        continue
    checked += 1
    for m in sorted(wanted):
        if m not in have:
            missing.append(f"{name}: {m} is not offered any more")
    # Listed is not enough (a model can stay listed but be closed to new keys): one tiny answer.
    if llm and llm in have:
        try:
            if name == "anthropic":
                body, url, h = {"model": llm, "max_tokens": 5, "messages": [{"role": "user", "content": "Say OK"}]}, f"{base}/messages", {"x-api-key": key.strip(), "anthropic-version": "2023-06-01"}
            else:
                body, url, h = {"model": llm, "max_tokens": 5, "messages": [{"role": "user", "content": "Say OK"}]}, f"{base}/chat/completions", {"authorization": f"Bearer {key.strip()}"}
            req = urllib.request.Request(url, json.dumps(body).encode(), {**h, "content-type": "application/json", "user-agent": "mosaik-mcp-check"})
            urllib.request.urlopen(req, timeout=60).read()
        except urllib.error.HTTPError as e:
            if e.code != 429:
                missing.append(f"{name}: {llm} answered {e.code}: {e.read()[:160].decode('utf-8', 'replace')}")
        except Exception as e:
            missing.append(f"{name}: {llm}: {type(e).__name__}")
print(f"checked {checked} services; no key or no list: {', '.join(skipped) or 'none'}")
for m in missing:
    print("MISSING", m)
if missing:
    sys.exit(1)
if not checked:
    print("NOTHING CHECKED: set at least one service's key")
    sys.exit(2)
