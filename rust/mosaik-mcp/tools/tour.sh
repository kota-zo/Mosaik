#!/usr/bin/env bash
# A tour of mosaik-mcp's main features, on a data folder that is already signed in.
# Sends nothing to anyone: it reads, tries rules without running them, and checks the safety
# switches. Usage: tools/tour.sh [data folder] [binary]
set -u
DATA="${1:-$HOME/mosaik/lab/mcp-test}"
BIN="${2:-$(dirname "$0")/../target/debug/mosaik-mcp}"
M() { "$BIN" --data-dir "$DATA" "$@" 2>/dev/null; }
step() { printf '\n\033[1;36m━━ %s\033[0m\n' "$1"; }
short() { head -c "${1:-900}"; echo; }

step "1. Diagnostic (comptes, voix, offre, sécurité, config clients)"
M doctor

step "2. Les 5 dernières conversations"
M tool list_chats '{"limit":5}' | short 1200

CHAT=$(M tool list_chats '{"limit":1}' | grep -o '"chat_id": "[^"]*"' | head -1 | cut -d'"' -f4)
step "3. Lire la conversation la plus récente (texte des autres encadré <external>)"
M tool read_messages "{\"chat_id\":\"$CHAT\",\"limit\":3}" | short 1500

step "4. Recherche plein texte"
M tool search_messages '{"query":"ok","limit":3}' | short

step "5. Automatisations : les modèles prêts à l'emploi"
M tool automations '{"action":"templates"}' | grep -E '"name"|"what"' | head -16

step "6. Tester une règle à blanc (rien n'est envoyé)"
M tool automations '{"action":"test","rule":{"words":["prix"],"reply":"Voici mes prix"},"message":{"text":"Cest quoi ton prix ?","network":"whatsapp"}}'
M tool automations '{"action":"test","rule":{"words":["prix"],"reply":"Voici mes prix"},"message":{"text":"salut","network":"whatsapp"}}'
M tool automations '{"action":"test","rule":{"at":{"time":"08:00","days":[1,2,3,4,5],"utc_offset_minutes":60},"script":"print(1)"}}'

step "7. Un script Rhai : qui attend une réponse (lecture seule)"
M script - <<'EOF' | short 1200
let waiting = [];
for c in chats(50) { if c.unread != () && c.kind == "direct" { waiting.push(c.name + " (" + c.network + ")"); } }
print(if waiting.is_empty() { "Personne n'attend." } else { waiting.len() + " en attente : " + waiting.reduce(|s, v| if s == () { v } else { s + ", " + v }) });
EOF

step "8. Plafonds d'envoi par réseau et par compte"
M limits | short 1500

step "9. Coupe-circuit : panic bloque tout envoi, resume relance"
M panic "test de la visite"
M tool send_message "{\"chat_id\":\"$CHAT\",\"text\":\"ne doit pas partir\"}"
M resume

step "10. Jeton d'accès limité (lecture seule, WhatsApp seulement), puis révoqué"
M token create visite-test --networks whatsapp | tail -3
M token revoke visite-test

step "11. Ce que l'IA voit : nombre d'outils selon le profil"
for p in read chat calls full; do
  n=$( (printf '%s\n' '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"tour","version":"0"}}}' '{"jsonrpc":"2.0","method":"notifications/initialized"}' '{"jsonrpc":"2.0","id":2,"method":"tools/list"}'; sleep 3) | "$BIN" --data-dir "$DATA" --tools "$p" 2>/dev/null | grep '"id":2' | grep -o '"name":"[a-z_]*"' | wc -l)
  echo "  --tools $p : $n outils"
done

printf '\n\033[1;32mVisite terminée : rien n'"'"'a été envoyé.\033[0m\n'
