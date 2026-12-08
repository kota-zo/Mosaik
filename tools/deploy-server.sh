#!/usr/bin/env bash
# Deploys the licence server under both its names. "omnichat-license" runs the server, as
# always: its data, secrets and cron stay there, and the apps that never learn the new name
# (beta 4 and older, invitation links already shared) keep using it. "mosaik" is
# server/license/proxy.js: it passes every request on to "omnichat-license" through a service
# binding, and needs no secret. The server sees the name a request came by (ORIGINS) and uses it
# in its links (payment pages, invitations, terms).
#
#   tools/deploy-server.sh lab/secrets/license-wrangler.deploy-beta41.toml
#   DRY=1 tools/deploy-server.sh …     # writes the configs, deploys nothing
#
# The given config is the server's own (the one deployed until now); the one deployed adds the
# new name to ORIGINS. See docs/server-rename.md.
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
config="${1:?usage: tools/deploy-server.sh <the wrangler config of omnichat-license>}"
new_name="${NEW_NAME:-mosaik}"
new_origin="${NEW_ORIGIN:-https://$new_name.mosaik-app.workers.dev}"
grep -q '^name = "omnichat-license"' "$config" || { echo "$config is not the omnichat-license config" >&2; exit 1; }

dir="$(dirname "$config")"
server_out="$dir/license-wrangler.omnichat-license.toml"
proxy_out="$dir/license-wrangler.$new_name.toml"
python3 - "$config" "$server_out" "$proxy_out" "$new_name" "$new_origin" "$root/server/license/proxy.js" <<'EOF'
import re, sys
src, server_out, proxy_out, name, origin, proxy = sys.argv[1:]
text = open(src).read()
m = re.search(r'^ORIGINS = "([^"]*)"$', text, flags=re.M)
if m:
    have = [o.strip() for o in m.group(1).split(",") if o.strip()]
    if origin not in have:
        text = text.replace(m.group(0), 'ORIGINS = "' + ",".join(have + [origin]) + '"')
else:
    text, n = re.subn(r'^(ORIGIN = "[^"]*")$', r'\1\nORIGINS = "' + origin + '"', text, count=1, flags=re.M)
    assert n == 1, "no ORIGIN line in the config"
head = f"# Made by tools/deploy-server.sh from {src.rsplit('/', 1)[-1]}: do not edit, edit that one.\n"
open(server_out, "w").write(head + text)
open(proxy_out, "w").write(head + f'''name = "{name}"
main = "{proxy}"
workers_dev = true
compatibility_date = "2026-11-01"

# Every request goes to the server, as it came (proxy.js).
[[services]]
binding = "SERVER"
service = "omnichat-license"
''')
EOF
echo "configs: $server_out (the server), $proxy_out ($new_origin, passes everything on)"
[ -n "${DRY:-}" ] && exit 0

cd "$root"
npx --yes wrangler@4 deploy -c "$server_out"
npx --yes wrangler@4 deploy -c "$proxy_out"
