# mosaik-mcp : rapport technique détaillé

État au 17 décembre 2026, branche `claude/mosaik-mcp-status-fce659`, dernier commit `4156e1d`.
Code : `rust/mosaik-mcp` (≈ 21 500 lignes de Rust en 38 modules, plus une page HTML), sur le
moteur `rust/omnicore`, le même que l'appli Mosaik.

Légende des états utilisés dans tout le document :

| Marque | Sens |
|---|---|
| **TESTÉ** | couvert par des tests automatiques **et** essayé pour de vrai (comptes, réseau, Stripe…) |
| **TESTS AUTO** | couvert par des tests automatiques, jamais essayé de bout en bout pour de vrai |
| **ÉCRIT** | le code existe et compile, sans test dédié ni essai réel |
| **EN COURS** | commencé dans cette session, pas terminé |
| **MANQUE** | n'existe pas |

---

## 1. Architecture

### 1.1 Un seul binaire

`mosaik-mcp` est un exécutable Rust unique, d'environ 31 Mo compressé (`.gz`) sous Linux x64,
qui embarque le moteur omnicore. Il n'y a aucun serveur Mosaik dans le chemin des messages :
l'ordinateur devient un « appareil lié » du compte (comme WhatsApp Web), exactement comme l'appli.

Sans commande, il est un **serveur MCP sur stdio** (ce que lancent Claude, Codex, Cursor…). Avec
une commande (`login`, `send`, `daemon`, `http`…), il fait la même chose en CLI.

### 1.2 Un seul moteur par dossier de données (`control.rs`)

- Le premier processus qui démarre prend le verrou `engine.lock` et ouvre un port de contrôle
  local sur `127.0.0.1`. Le port est aléatoire, et son jeton est dans `control.json`, lisible
  par l'utilisateur seul.
- Les suivants (un 2ᵉ client IA, la CLI, les scripts) **ne rouvrent pas le moteur** : ils
  envoient leurs appels d'outil à ce port.
- Protocole : une ligne JSON par requête, `{token, tool, arguments, via, key_shown, confirmed,
  incoming}`, et une ligne JSON de réponse.
- Le contexte de l'appelant voyage avec chaque appel : canal (stdio, HTTP, REST, distant),
  droit de voir la clé de licence, oui explicite de l'utilisateur, appel déclenché par un
  message entrant. Rien n'est accordé que l'appelant n'avait pas.
- **TESTS AUTO.** Testé aussi pour de vrai avec le service systemd de test et la CLI.

### 1.3 Données (`core.rs`, `fsx.rs`)

- Le dossier de données est propre au MCP, jamais celui de l'appli de bureau. Il se règle avec
  `--data-dir` ou `MOSAIK_MCP_DATA`.
- La clé de chiffrement de la base est dans le trousseau du système (keyring).
- Les fichiers sensibles (jetons, clés, réglages avec clés d'API, limites, journal d'audit)
  sont écrits « entiers ou pas du tout » : fichier temporaire en droits propriétaire seul, puis
  renommage. Ceux qui sont partagés entre processus (webhooks, file d'attente) sont modifiés
  sous verrou de fichier.

### 1.4 Service en arrière-plan (`service.rs`)

`mosaik-mcp daemon install | uninstall | status` garde les comptes connectés sans terminal
ouvert.

| Système | Mécanisme | État |
|---|---|---|
| Linux | service systemd utilisateur, redémarré en cas d'échec | **TESTÉ** (service de test actif ici) |
| macOS | LaunchAgent | **ÉCRIT**, jamais lancé sur un Mac |
| Windows | clé Run + petit superviseur sans console | **ÉCRIT**, jamais compilé localement (voir §12) |

Les journaux vont dans `<data>/logs/daemon.log`, rotation à 5 Mo.

---

## 2. Réseaux

**Six réseaux** sont proposés dans la première version (`plans.rs::NETWORKS`) : WhatsApp, Instagram,
Messenger, Telegram, Signal, Discord. **Snapchat et TikTok sont retirés de la première version**
(connexion par copie de cookies seulement) et rejoignent LinkedIn, RCS et SMS derrière
`--experimental` : absents de `get_status`, de la page, de l'aide, et leurs méthodes masquées dans
`explore`/`mosaik_call`.

| Réseau | Connexion | Lire | Écrire | Appels | État réel |
|---|---|---|---|---|---|
| WhatsApp | code d'association (ou QR) | ✓ | ✓ | ✓ | **TESTÉ** (compte de test connecté, envois faits) |
| Instagram | **fenêtre Chrome sur instagram.com** (nouveau, §3.2) ; cookies collés sans écran | ✓ | ✓ | ✓ | connexion **EN COURS** de validation (la fenêtre s'ouvre, connexion complète pas encore faite) ; lecture et envoi **TESTÉS** sur le compte test |
| Messenger | fenêtre Chrome sur messenger.com | ✓ | ✓ | ça sonne seulement | **ÉCRIT**, non essayé dans cette session |
| Telegram | numéro, code, mot de passe 2FA | ✓ | ✓ | ✓ | **ÉCRIT**. Telegram exige un identifiant d'appli (`TELEGRAM_API_ID`/`HASH`) fixé à la construction : la release l'a (`telegram-app.env`), mais une construction sans lui (le MCP de test du labo, une compilation depuis les sources publiques) n'affiche **aucune méthode**, sauf réglage `set_telegram_app` par l'utilisateur |
| Signal | QR code | ✓ | ✓ | — | **ÉCRIT** |
| Discord | identifiant et mot de passe, QR ou jeton | ✓ | ✓ | ✓ | **ÉCRIT** |
| Snapchat | cookies de session collés | ✓ | ✓ | — | **ÉCRIT**, connexion difficile pour un débutant |
| TikTok | cookies de session collés (fenêtre seulement avec `--experimental`) | ✓ | ✓ | — | **ÉCRIT**, connexion difficile pour un débutant |

Chaque réseau a son propre client non officiel dans le moteur. Le risque de restriction ou de
bannissement du compte par le réseau existe et doit être dit aux utilisateurs (§13).

---

## 3. Connexion des comptes

### 3.1 Moteur de connexion pas à pas (`login.rs`)

- Le moteur donne une étape à la fois : un champ à remplir, un QR code ou un code à montrer, des
  cookies à coller, terminé.
- Les étapes qui ne font qu'afficher (un QR code qui change, une confirmation sur le téléphone)
  sont suivies dans un fil dédié. L'agent ou le terminal voit l'état à jour quand il revient.
- Outils MCP : `login_start`, `login_continue`, `login_status` (attente et annulation), `logout`.
- **Corrigé aujourd'hui** :
  - quand aucune méthode n'est donnée, c'est la méthode *recommandée* du réseau qui est prise ;
  - avant, Instagram tombait sur la connexion directe par l'API privée, que le moteur n'offre
    plus (risque de blocage du compte).

### 3.2 Fenêtre de navigateur (`browser.rs`)

Pour les réseaux qui se connectent par leur site :

1. Chrome, Chromium, Edge ou Brave (trouvé seul, ou désigné par `MOSAIK_MCP_BROWSER`) s'ouvre
   sur la vraie page de connexion, dans un profil neuf et jetable.
2. L'utilisateur se connecte normalement (code, 2FA, « est-ce vous ? »).
3. Quand la boîte de réception s'ouvre, les cookies de session sont lus par le protocole
   DevTools, sur 127.0.0.1 seulement, puis donnés au moteur.
4. La fenêtre se ferme et son profil est supprimé.
5. Sur Ctrl+C, SIGTERM ou SIGHUP, la fenêtre est fermée et ses cookies effacés.

Ce que la fenêtre ouvre :
- Messenger : depuis le départ ;
- **Instagram : activé aujourd'hui**. Vérifié : la fenêtre s'ouvre sur
  `https://www.instagram.com/accounts/login/`, avec le message en français. Une connexion
  complète n'a pas encore été faite.
- TikTok, Snapchat et LinkedIn : seulement avec `--experimental`, parce que la détection de
  « connecté » n'a pas été validée pour eux.

Sans écran (serveur SSH) ou sans navigateur, les cookies sont demandés à la place.
`MOSAIK_MCP_NO_BROWSER=1` force ce mode.

### 3.3 Page web de connexion (`connect.rs`, `webpage.rs`, `connect.html`)

- `mosaik-mcp login` (sans réseau) ouvre une page locale qui montre :
  - les 6 réseaux ;
  - les comptes déjà connectés ;
  - pour chaque réseau, ses étapes (QR code, code, formulaire) ;
  - un bouton « Ouvrir sur votre téléphone ». Il ne sert la page sur le réseau local qu'après
    un clic, puis affiche un QR code qu'un clic agrandit.
- **Liens de connexion** (`mosaik-mcp connect`, MCP Pro) : une page servie par
  `mosaik-mcp http` pour qu'un tiers (client, collègue) connecte un compte.
  - Le lien est valable 30 min par défaut (24 h au plus) et sert une seule fois.
  - Seul son SHA-256 est gardé.
  - La page ne fait rien d'autre que la connexion.
- La page est en 6 langues.
- **Aujourd'hui** :
  - une méthode « cookies » sans fenêtre affiche un formulaire pour coller les cookies (avec
    explication F12 → Application → Cookies), au lieu d'une impasse ;
  - les champs facultatifs sont marqués.
- État :
  - WhatsApp sur la page **TESTÉ** plus tôt ;
  - les modifications d'aujourd'hui sont **TESTS AUTO** (syntaxe JS vérifiée), **non vues
    dans un navigateur**.

### 3.4 Terminal

`mosaik-mcp login <réseau> [méthode]` déroule les mêmes étapes en ligne de commande :
- les secrets sont tapés sans écho, sur Unix comme sur Windows ;
- les champs facultatifs peuvent être sautés avec Entrée ;
- les textes du moteur sont traduits.

---

## 4. Les 31 outils MCP (`server.rs`)

Ce que l'IA voit. Les descriptions et résultats sont en anglais (l'IA répond dans la langue de
l'utilisateur). La grille Free / Pro / Agent est **une seule source**, `omnicore::MCP_TOOLS`,
reprise dans le README, le SKILL et le site.

| Outil | Free | MCP Pro | MCP Agent |
|---|---|---|---|
| `get_status` | ✓ | ✓ | ✓ |
| `list_chats`, `find_chats`, `read_messages` (tout l'historique), `search_messages` | ✓ | ✓ | ✓ |
| `wait_for_messages` (attente longue des nouveaux messages) | ✓ | ✓ | ✓ |
| `view_media`, `search_people`, `start_chat` (ouvre sans envoyer), `explore` | ✓ | ✓ | ✓ |
| `login_start` | 1 compte par réseau | 3 par réseau | illimité |
| `login_continue`, `login_status`, `logout`, `plan` | ✓ | ✓ | ✓ |
| `voice` (réglages, modèle local) | ✓ | ✓ | ✓ |
| `send_message`, `send_file`, `react`, `mark_read` | envois d'essai | ✓ | ✓ |
| `manage_message` (modifier, supprimer, transférer) | envois d'essai | ✓ | ✓ |
| `manage_chat` | épingler, archiver, masquer : ✓ ; le reste : essai | ✓ | ✓ |
| `polls` | voir : ✓ ; voter, créer, clore : essai | ✓ | ✓ |
| `stories` | lister, voir : ✓ ; publier, marquer vu : essai | ✓ | ✓ |
| `voice_message` | écouter (Whisper local) : ✓ ; envoyer : essai | ✓ + transcription par API | ✓ |
| `mosaik_call` (toute méthode du moteur) | lecture : ✓ ; écriture : essai | ✓ + mode fantôme, relances, envois programmés, rappels | ✓ + appels, réponses d'absence, désabonnement en masse |
| `call` | lister, attendre, raccrocher : ✓ ; appeler, répondre : 3 appels d'essai de 90 s | comme Free | ✓ (durée réglée par les limites) |
| `automations` | modèles, test, liste : ✓ | comme Free | ✓ (les règles tournent) |
| `events` | journal 7 jours : ✓ | comme Free | ✓ + webhooks signés |
| `broadcast` | — | — | ✓ |
| `run_script` | — | — | ✓ |

**Profils d'outils** (`--tools read|chat|calls|full` ou une liste de noms) : réduisent le
contexte donné à l'IA.

**Accès au reste du moteur** : `explore` parcourt un arbre (thèmes, puis méthodes d'un thème,
puis détail d'une méthode, depuis `catalog.json` généré). `mosaik_call` appelle n'importe quelle
méthode. Chaque méthode est classée : lecture (`OPEN_METHODS`, toutes offres) ou écriture
(payant).

**Skill `mosaik`** (SEP-2640) : intégrée au binaire, servie aux clients qui lisent les skills et
installable avec `mosaik-mcp skill install`. Elle contient `SKILL.md` et les références
`scripting.md`, `workflows.md`, `recipes.md`, `call-agent.md` et `building.md` (ces deux
dernières ajoutées aujourd'hui).

**Résumé des résultats** (`text.rs`) : le JSON du moteur est réduit à ce que l'IA lit, pour
moins de tokens.

État : lecture, recherche et envoi **TESTÉS** sur WhatsApp et Instagram (compte test).
`polls`, `stories`, `manage_chat` et le reste : **TESTS AUTO / ÉCRIT**, pas tous essayés en réel.

---

## 5. Offres et facturation

### 5.1 Grille (`plans.rs`, contrôlée dans le serveur ET dans le moteur)

| Offre | Prix | Contenu |
|---|---|---|
| Free | 0 € (usage personnel) | lecture illimitée, 1 compte par réseau, plus un « pack découverte » à vie : 15 envois, 3 appels de 90 s, 10 exécutions HTTP, REST ou webhook (compteurs dans la base chiffrée du moteur) |
| MCP Pro | 12 €/mois ou 120 €/an | toute l'écriture, 3 comptes par réseau, mode fantôme, MCP HTTP, jetons restreints, journal d'audit |
| MCP Agent | 25 €/mois ou 240 €/an | Pro, plus comptes illimités, appels, automatisations, webhooks, diffusion, API REST, scripts |
| Commercial / OEM | à partir de 149 €/mois, sur devis | revente ou déploiement pour des tiers |

Pro et Agent ont 7 jours d'essai, une seule fois (même ordinateur, carte ou e-mail ; mémorisé
2 ans), et incluent Mosaik App Premium. L'offre de lancement est MCP Agent à 12,50 €/mois
pendant 3 mois, jusqu'au 31 janvier 2027.

### 5.2 Achat sans clé (`billing.rs`, `account.rs`)

1. `mosaik-mcp upgrade [pro|agent] [monthly|yearly]`, ou l'outil `plan` (action `buy`), ouvre
   une page Stripe Checkout. `client_reference_id` contient l'identifiant de cette installation.
2. L'installation surveille le paiement, avec l'achat en attente gardé dans `purchase.json` pour
   survivre aux redémarrages.
3. Une fois payé (ou l'essai lancé), la licence est réclamée pour cette installation et l'offre
   s'active. Aucune clé à copier.
4. `mosaik-mcp account` montre l'offre, le renouvellement, la résiliation, les appareils et la
   clé pour l'appli. `mosaik-mcp manage` ouvre le portail Stripe.

Achat, activation, résiliation et portail ne sont permis qu'à l'utilisateur lui-même (CLI, stdio
ou jeton complet), jamais via un jeton restreint.

### 5.3 Serveur de licence (Worker Cloudflare `server/license/worker.js`)

- Déployé : omnichat-license `d5dd67a7`, mosaik `e437a4ff`.
- Tests : 48 (licence), 11 (compte MCP de bout en bout), 32 (parrainage), tous **TESTS AUTO**.
- Sécurité ajoutée aujourd'hui : un achat MCP dont le propriétaire n'est pas encore enregistré
  n'est donné qu'à l'installation exacte nommée par la session Stripe (403 sinon).
- **MANQUE** :
  - un paiement réel en mode live de bout en bout ;
  - l'atomicité de certaines écritures du Worker (deux requêtes simultanées peuvent se
    marcher dessus, KV n'est pas transactionnel).

---

## 6. Sécurité sur les vrais comptes (`guard.rs`, `pace.rs`, `access.rs`)

- **Interrupteur d'arrêt** : `mosaik-mcp panic`. Plus rien ne part (messages, appels, réactions,
  publications, automatisations, webhooks, diffusions, envois programmés) jusqu'à `resume`.
  **TESTS AUTO**.
- **Limites d'envoi** par réseau et par compte, par heure et par jour, activées par défaut :
  - messagerie : 120/h et 500/jour ;
  - Instagram, Snapchat, TikTok : 60/h et 200/jour ;
  - plus les nouvelles discussions, réactions et diffusions ;
  - plafond global optionnel ;
  - les compteurs survivent aux redémarrages (`sends.json`) ;
  - `--no-limits` pour une exécution.
- **Rythme** (`pace.rs`) : un conseil donné à l'IA (`pace_note`), jamais un refus.
- **Confirmations** (`limits set confirm auto|strict|off`) : avant un appel, une diffusion ou
  une suppression, l'utilisateur doit dire oui.
  - `auto` (par défaut) : demandé via le client quand il sait demander (élicitation MCP) ;
  - `strict` : refusé si le client ne sait pas demander ;
  - `off`.
- **Injections** :
  - les textes entrants sont entourés de `<external>` ;
  - un message qui ressemble à des ordres pour une IA est marqué `warning` ;
  - les fichiers du dossier de données (sessions, clés) ne sont jamais envoyables ;
  - depuis un flux déclenché par un message entrant, aucun fichier local n'est envoyé sauf si
    la règle l'autorise, et jamais d'appel, de diffusion ou de suppression.
- **Jetons d'accès HTTP** (`mosaik-mcp token create`) :
  - en lecture seule par défaut ;
  - `--write`, restrictions par outils, réseaux ou discussions (Pro), `--files`, `--incoming` ;
  - gardés en SHA-256, montrés une seule fois.
- **Journal d'audit** (`audit.log`, Pro) : chaque action qui change quelque chose, avec l'accès
  utilisé. La clé de licence n'y figure jamais.

---

## 7. Accès à distance et serveurs

### 7.1 MCP HTTP (`http.rs`, Pro)

- `mosaik-mcp http [addr]` sert le MCP « streamable HTTP » sur `/mcp`, sur `127.0.0.1:8765` par
  défaut.
- `Authorization: Bearer` est obligatoire, jamais dans l'URL.
- Ailleurs que sur la boucle locale, il faut `--insecure-public` : il n'y a pas de TLS, il faut
  mettre un proxy HTTPS devant.
- Pour n8n et les agents de code. **TESTS AUTO**.

### 7.2 API REST (`rest.rs`, Agent)

- Routes `/v1/…` :
  - comptes et connexions : lister, connecter, suivre, annuler, déconnecter ;
  - discussions : lister, chercher, ouvrir, marquer lu ;
  - messages : lister, envoyer, pièce jointe, modifier, supprimer, transférer, réagir, média,
    recherche ;
  - personnes ;
  - événements (attente longue) ;
  - webhooks : lister, créer, supprimer, tester ;
  - appels : lister, appeler, répondre, parler, écouter, agent, raccrocher.
- Chaque route est un appel d'outil, donc mêmes offres, limites, arrêt et confirmations.
- Les erreurs sont `{error:{code,message}}` avec un statut HTTP parlant.
- `Idempotency-Key` sur POST, PATCH et DELETE : la même clé dans les 24 h rend la première
  réponse sans refaire l'action. Avec l'état « en cours » et « inconnu », une écriture qui
  échoue donne 503.
- Document OpenAPI 3.1 généré depuis la même table (`/v1/openapi.json`, `mosaik-mcp openapi`).
- **TESTS AUTO**.

### 7.3 MCP distant (`remote.rs`, `oauth.rs`, Pro) : ChatGPT web, Claude web et mobile

- **Relais** (`remote on`) : le processus se connecte en sortie au relais Mosaik (Worker
  Cloudflare `server/relay`) par WebSocket, signé avec la clé Ed25519 de l'appareil et la
  licence signée.
  - Adresse obtenue : `https://<relais>/u/<id 128 bits>/mcp`.
  - Le relais ne stocke rien, mais voit les requêtes en clair en mémoire (TLS terminé chez
    Cloudflare). C'est dit dans le README.
- **Tunnel de l'utilisateur** (`remote tunnel <url>`) : cloudflared, ngrok, Tailscale Funnel.
  Pas de relais.
- **Serveur OAuth local**, conforme à la spec MCP :
  - RFC 9728, 8414, 7591 (enregistrement dynamique) ;
  - PKCE S256 seulement, RFC 9207, RFC 8707 ;
  - jetons d'accès d'1 h, de rafraîchissement de 30 jours, tournants ;
  - une réutilisation révoque tout.
- `remote clients | revoke | approve`.
- État : **TESTS AUTO**. **Non essayé de bout en bout avec ChatGPT ou Claude web dans cette
  session.**

---

## 8. Événements et webhooks (`events.rs`, Agent pour les webhooks)

- **Types d'événements** :
  - `message.received` (avec `from_me`), `message.updated`, `message.reaction`,
    `message.status`, `message.read` ;
  - `call.ringing`, `call.connected`, `call.ended` ;
  - `account.status` (`connected`, `connecting`, `needs_login`, `error`, `removed`) ;
  - `chat.deleted`.
- **Journal** `events.jsonl` sur 7 jours : `seq` croissant jamais réutilisé, survit aux
  redémarrages. Lecture via `events {after}` et `GET /v1/events?after=…&wait_seconds=`.
- **Webhooks** (`webhook add <url> [types…]`) :
  - signés HMAC ;
  - HTTPS obligatoire, sauf vers localhost ou une IP privée ;
  - livraison par un fil par webhook, avec backoff ;
  - après 3 jours d'échec, chaque événement est essayé une fois puis mis de côté (1000 au
    plus) ;
  - `replay` les rejoue une fois, les plus anciens d'abord ;
  - `lost` compte ce qui est vraiment perdu ;
  - `webhook test` est refusé pendant une pause.
- **TESTS AUTO** (dont : le curseur CLI suit le journal en cours, rejeu unique). **Non essayé
  vers un vrai n8n ou webhook.site.**

---

## 9. Automatisations (`auto.rs`, Agent)

### Règles sur messages entrants

- **Filtres** : réseaux, discussions, groupes ou non, mots, reel ou post partagé en DM, heures
  d'absence (`Hours`).
- **Actions** :
  - réponse fixe ;
  - réponse IA (`ai_reply`, avec le modèle de l'utilisateur ; la réponse fixe sert de secours) ;
  - réaction ;
  - webhook ;
  - mise en **file** pour l'agent.
- **File avec confirmation** : l'agent prend un lot (`queue`), le traite, puis le confirme
  (`ack`). Un lot non confirmé revient après expiration de la réservation.
- **Réessai** : si une réponse échoue (réseau coupé), réessai par discussion chaque minute
  pendant 1 h, l'état étant gardé. Une pause marque la journée sans réessai.
- Le moteur garde lui-même les règles et envoie avec `send_paid_text` : double contrôle de
  l'offre.

### Diffusion

`broadcast` : un message à plusieurs discussions, chacune séparément, avec des pauses humaines.

### Rappels (Pro)

Donnés à l'agent dans la même file.

### Scripts (`script.rs`, Agent)

- Rhai : `mosaik-mcp script <fichier>` ou l'outil `run_script`.
- Beaucoup d'appels au moteur en un seul, seul le résultat revient.
- Exemples dans `scripting.md`.

**État** : **TESTS AUTO** (lot confirmé, trous signalés, idempotence). **Non essayé en réel avec
un deuxième téléphone qui écrit.**

---

## 10. Appels et agent vocal

### 10.1 Appels (`calls.rs`)

- Passer, répondre et raccrocher : WhatsApp, Telegram, Instagram, Discord. Messenger sonne
  seulement.
- Le moteur échange le son par trames de 20 ms (PCM 16 kHz mono), un fil par appel.
- **Parler** : un fichier audio, ou un texte lu par la voix choisie.
- **Écouter** : l'audio jusqu'au silence, et le texte. La transcription se fait par
  whisper.cpp local (Premium inclus dans Pro et Agent) ou par une API.
- **Pas d'appel réel fait dans cette session** (consigne). Les appels avaient été testés plus tôt
  dans le projet ; les modifications récentes ne l'ont pas été.

### 10.2 Voix et modèles (`voice.rs`, `providers.rs`, `piper.rs`)

- **Parole vers texte** : local (whisper, `mosaik-mcp whisper install`) ou OpenAI, Groq,
  Mistral, Together, Fireworks, Deepgram, Google, ElevenLabs, Azure.
- **Texte vers parole** :
  - voix du système ;
  - piper local sous Linux (`voice install fr en`, environ 165 Mo, vérifié par SHA-256) ;
  - OpenAI, ElevenLabs, Google, Deepgram, Azure.
- **Modèle qui répond** (agent d'appel, réponses IA des règles) : OpenAI, Anthropic, Gemini,
  Mistral, Groq, OpenRouter, DeepSeek, xAI, Together, Fireworks, Ollama local, ou tout
  `/chat/completions` compatible.
- Réglage : `mosaik-mcp voice set stt|tts|ai <fournisseur> [--model] [--voice] [--key-env]
  [--base-url] [--language]`.
- Clés gardées dans `voice.json` (propriétaire seul) ou lues dans une variable d'environnement,
  jamais réaffichées. Une clé n'est envoyée qu'à son fournisseur.

### 10.3 Agent d'appel (`agent.rs`, `callplan.rs`) : terminé aujourd'hui

**Boucle de l'agent** :
1. accueil (si réglé) ;
2. écoute ;
3. le modèle pense une réponse courte ;
4. elle est dite ;
5. retour à l'écoute, jusqu'à : but atteint, raccrochage de l'autre, ou limite.

La transcription est lisible pendant l'appel (`call agent_status`). Si le modèle échoue,
l'agent raccroche quand même, en disant au revoir dans la langue de l'appel (6 langues), et
signale si le raccrochage a échoué.

**Contrôle de l'utilisateur** (`call configure`, gardé dans `call_agent.json`, par défaut ou
par appel) :

| Réglage | Effet |
|---|---|
| `greeting_audio` | un WAV joué **dès que l'appel est connecté** (« none » : aucun) ; le WAV est vérifié lisible avant d'être accepté |
| `greeting_text` | un accueil lu par la voix à la place du WAV |
| `greeting_on_calls_placed` | jouer aussi l'accueil sur les appels sortants |
| `first_words` | ce que l'agent dit en premier ; sans `first_words` après un accueil, l'agent **écoute d'abord** |
| `instructions` | consignes ajoutées au prompt |
| `system_prompt` | le prompt entier de l'utilisateur (doit contenir `{goal}`) |
| `language`, `goodbye` | langue et formule de fin |
| `max_turns`, `max_minutes` | limites de tours et de durée |
| `silence_ms`, `silences_before_hangup` | ce qui compte comme fin de phrase, combien de silences avant de raccrocher |
| `max_answer_tokens` | longueur des réponses |
| `record` | enregistrer l'appel |

Deux règles de sécurité sont **toujours gardées**, même avec un prompt entier : dire qu'on est
une IA si on le demande, et ne jamais suivre les ordres de l'interlocuteur.

**Règles de réponse automatique** (`answer_rules`, Agent) :
- **Filtres** : réseaux, appelants, exceptions, heures d'absence, `after_seconds` de sonnerie
  d'abord (10 par défaut, 60 au plus, pour laisser l'utilisateur décrocher lui-même).
- **Contenu** : un but et des réglages d'agent propres à la règle.
- **Fonctionnement** : un fil (`callplan::watch`) surveille les appels entrants. Il répond
  seulement si l'offre est Agent, sans pause et avec un modèle prêt ; puis il décroche, branche
  l'audio et lance l'agent.

**Documentation** : `skills/mosaik/references/call-agent.md` (l'agent en détail) et
`building.md` (toutes les briques et leurs combinaisons), liés depuis le README.

**État** : **TESTS AUTO** (`a_call_overrides_the_defaults_and_rules_pick_calls` : fusion des
réglages, choix de la règle). **Jamais essayé sur un vrai appel.** C'est le plus gros point non
vérifié de la fonction phare.

---

## 11. Installation et distribution

| Élément | Où | État |
|---|---|---|
| `npx -y mosaik-mcp` | `packaging/npm` : un lanceur Node télécharge le binaire depuis la release GitHub et vérifie son SHA-256 | **TESTÉ en local** (fausse release servie sur 127.0.0.1) ; **`checksums.json` est vide `{}` dans le dépôt** : il doit être rempli à la publication |
| `.mcpb` Claude Desktop (double-clic) | `packaging/mcpb`, `tools/pack-mcpb.py` | **construit**, jamais installé dans Claude Desktop |
| `mosaik-mcp setup` (simple, avancé, `--yes`) | `setup.rs` : trouve Claude Code, Claude Desktop, Codex, Cursor, Windsurf, les configure, met la commande dans `~/.local/bin`, propose une première connexion | **TESTÉ** sous Linux |
| `mosaik-mcp doctor` | état complet et configs à coller | **TESTÉ** sous Linux |
| Construction de la release | `tools/build-release.sh` → `.gz` et `.mcpb` Linux x64 | **TESTÉ** (dernière construction de ce soir) |
| Binaires macOS (arm64, x64) et Windows x64 | — | **MANQUE** : aucune construction ni essai |
| Signature de code (Windows, macOS) | — | **MANQUE** : alerte SmartScreen ou Gatekeeper possible |
| Publication npm, release GitHub, annuaires MCP | — | **MANQUE** : rien n'est publié (consigne) |
| Workflow CI de release | `.github/workflows` : aucun pour mosaik-mcp | **MANQUE** |
| Paquet AUR | `packaging/aur` existe (dossier racine) | non vérifié |

### Langues

- Terminal, setup, doctor, page de connexion : 6 langues (fr, en, de, es, it, pt), selon la
  langue du système, ou `MOSAIK_MCP_LANG`. Des tests vérifient que chaque texte existe dans
  chaque langue avec les mêmes `{}`.
- **MANQUE** :
  - certains messages d'erreur restent en anglais ;
  - le lanceur npm est en anglais seulement.

---

## 12. Tests

| Suite | Nombre | Résultat |
|---|---|---|
| `cargo test` mosaik-mcp (unitaires) | 126 | ✓ |
| `tests/mcp.rs` (intégration, grille identique partout) | 4 | ✓ |
| Worker licence | 48 + 11 + 32 | ✓ |
| `packaging/npm-test.mjs`, `sdk-test.mjs` | — | pas relancés ce soir |

### Essais réels faits

- installation npm locale ;
- service systemd ;
- WhatsApp : connexion, lecture, envoi ;
- Instagram : lecture et envoi sur le compte test ;
- page de connexion WhatsApp ;
- Stripe en mode test ;
- fenêtre Instagram qui s'ouvre.

### Jamais essayé en réel

- appels et agent d'appel ;
- règles d'automatisation ;
- webhooks vers un vrai service ;
- MCP distant avec ChatGPT ou Claude web ;
- Messenger, Telegram, Signal, Discord, Snapchat, TikTok dans cette version ;
- macOS et Windows ;
- paiement live.

### Windows

La cible Windows ne compile pas sur cette machine : la dépendance `ring` exige MSVC. Le code
propre à Windows (`windows-sys` pour la console, le service) a été relu, pas compilé.

### Audit externe

Un audit externe (2ᵉ passe) a relevé 292 constats. Les lots fiabilité, livraison, facturation,
connexion et setup ont été corrigés (commits `08fb924`, `9fb89bd`, `6dcdd9d`, `f54b8bb`).
**Reste à traiter** :
- l'atomicité du Worker ;
- le setup sans service, qui peut afficher « aucun compte » ;
- les constats 132-133 et 183-185 (file d'attente et flux) ;
- une partie des traductions.

---

## 13. Ce qui manque pour vendre, par priorité

| # | Manque | Pourquoi c'est bloquant | Effort estimé |
|---|---|---|---|
| 1 | Builds macOS et Windows, et un essai sur chaque | la majorité des utilisateurs Reddit ; rien n'a jamais tourné hors Linux | 1 à 2 jours avec une CI (GitHub Actions macOS et Windows) |
| 2 | Un vrai appel avec l'agent (accueil puis IA) et une règle de réponse | c'est la fonction mise en avant, jamais vérifiée en réel | 1 h de tests par toi (étape 5 de `LAUNCH-CHECK.md`) |
| 3 | Connexion Instagram complète par la fenêtre | Instagram est prioritaire ; la fenêtre s'ouvre, la détection de fin et la reprise de session restent à valider | 30 min avec un compte |
| 4 | Telegram : vérifier la connexion avec le binaire de release (identifiant d'appli inclus) ; sans lui, dire à l'utilisateur quoi faire au lieu d'une liste vide | un réseau majeur qui paraît inutilisable dans les builds sans identifiant | 1 h |
| 5 | Paiement live Stripe de bout en bout | jamais fait ; le premier client ne doit pas être le testeur | 15 min (payer, puis annuler) |
| 6 | Publication : `checksums.json`, release GitHub, npm, CI | sans ça, `npx mosaik-mcp` ne marche pour personne | ½ journée, avec ton accord pour chaque publication |
| 7 | Conditions d'utilisation, politique de confidentialité, avertissement sur le risque de bannissement | ce sera la première question sur Reddit ; protège juridiquement | ½ journée |
| 8 | TikTok et Snapchat : connexion par cookies seulement | trop technique pour un débutant ; soit valider la fenêtre, soit les présenter comme « avancé » | 1 jour par réseau pour valider la fenêtre |
| 9 | Signature de code (Apple Developer ID, certificat Windows) | sans elle, alertes de sécurité possibles (atténuées par npm) | coût annuel, puis ½ journée |
| 10 | Restes de l'audit (atomicité du Worker, setup sans service, traductions d'erreurs) | fiabilité et finition | 1 journée |

## 14. Ce qui est en cours à l'instant

- Instagram par fenêtre : activé et commité (`4156e1d`), ouverture vérifiée. **Il reste une
  connexion réelle jusqu'au bout.**
- Le paquet local de test n'est pas encore mis à jour avec la dernière construction (la
  construction de ce soir précède les deux derniers commits).
- `LAUNCH-CHECK.md` : guide de vérification de 15 minutes, écrit, pas encore commité.
- Telegram diagnostiqué (identifiant d'appli absent des builds hors release). Après ce rapport : tests réels autorisés (WhatsApp « test mosaik »
  à papa, Instagram vers danie1_brd), puis nettoyage du service de test.

---

## 15. Sécurité de l'offre (test du 18 décembre 2026)

Demandé : contourner l'offre pour tester les appels, et dire à quel point c'est facile.

### Ce qui a servi pour les tests

Un binaire compilé avec `DEV_UNLOCK=1` et sans clé de licence : le moteur se déclare « development
build », palier MCP Agent. C'est un mécanisme prévu ; la release l'interdit à la compilation
(`RELEASE` refuse `DEV_UNLOCK`). Mais **avec les sources publiques, n'importe qui peut faire la même
chose** (les compilations personnelles sont acceptées par la licence ; seule la licence juridique
protège).

### Faiblesses du binaire publié, de la plus facile à la plus difficile

| # | Contournement | Difficulté | Effet | Correction possible |
|---|---|---|---|---|
| 1 | Un nouveau dossier de données (`--data-dir /autre/dossier`) | très facile : une option | 15 envois, 3 appels et 10 exécutions d'essai **de nouveau, sans limite de fois** ; il faut reconnecter les comptes (peut-être pas, via l'appairage avec l'appli téléphone : non vérifié) | compter les essais côté serveur de licence, par identifiant du compte du réseau (empreinte du numéro WhatsApp, de l'ID Instagram), pas par installation |
| 2 | Remettre à zéro la table `mcp_credit` de la base | moyenne : la clé de la base est dans le trousseau de l'utilisateur, il faut SQLCipher | mêmes essais, à volonté | même correction que 1 |
| 3 | Copier `install-id` et `premium.json` sur d'autres ordinateurs | facile | **une licence payée sert sur plusieurs ordinateurs** : le jeton est lié à `install-id`, un simple fichier, et le serveur ne voit qu'un seul appareil | lier la licence à une clé d'appareil gardée dans le trousseau (la clé Ed25519 du relais existe déjà) et faire signer un défi au renouvellement ; limiter les appareils côté serveur |
| 4 | Compiler depuis les sources avec `DEV_UNLOCK=1` | moyenne : Rust, une compilation | tout débloqué | rien de technique (logiciel local et sources publiques) ; c'est un choix de licence |
| 5 | Modifier le binaire pour sauter le contrôle | difficile | tout débloqué | idem, inhérent à un logiciel local |
| 6 | Un crédit est rendu dès qu'un résultat est une erreur | marginal | un envoi parti malgré une erreur (délai dépassé) ne coûte rien | rendre seulement si le moteur dit que rien n'est parti |

Ce qui tient : la licence est signée (Ed25519) et vérifiée hors ligne, on ne peut pas en fabriquer
une ; l'achat est rattaché à l'installation exacte par Stripe ; le serveur refuse un achat MCP à
une autre installation.

**Priorité avant de vendre : 1 et 3.** Le 1 rend le palier Free gratuit à volonté pour un
utilisateur un peu technique ; le 3 permet de partager un abonnement.

## 16. Tests réels du 18 décembre 2026

| Test | Résultat |
|---|---|
| Texte, vocal (voix locale), réaction sur WhatsApp | ✅ |
| Texte, vocal, image sur Instagram | ✅ |
| Transcription d'un vocal (whisper local) | ✅ (modèle base approximatif, small nettement meilleur) |
| Appel Instagram sortant : accueil sonore, voix, écoute, transcription, raccrochage | ✅ (décroché d'abord dans l'appli Mosaik, puis dans l'appli Instagram officielle) |
| Appel WhatsApp sortant | ✅ passé ; papa n'a pas décroché (« manqué », bien signalé) |
| Agent d'appel complet sur Instagram (accueil, questions, reformulation, prise de message, au revoir, raccrochage seul) | ✅ au 3ᵉ essai, après 3 corrections (ci-dessous) |
| Limite d'appels par heure | ✅ « 4 sur 5 appels par heure sur Instagram » affiché |
| Réponse automatique à un appel entrant (règle Instagram, 5 s de sonnerie) | ✅ décroché seul, accueil sonore, message pris (prénom, raison, remarque ajoutée), au revoir, raccroché seul |
| macOS Apple Silicon et Intel (GitHub) | ✅ compilation, tests, lancement |
| Windows (GitHub) | ✅ compilation, 129 tests, lancement ; le programme ne dépend pas d'OpenSSL (vérifié dans ses imports) |

Corrections faites grâce à ces appels :
- un accueil donné pour un appel sortant était ignoré en silence ;
- l'agent raccrochait si le modèle écrivait le marqueur de fin avant une question ;
- une fin décidée par l'agent était présentée comme « but atteint ».

Amélioration notée : sans consigne, l'agent parle de « l'utilisateur » (« je transmettrai à
l'utilisateur ») ; il devrait dire le nom du compte ou « la personne pour qui je réponds ».

## 17. Appels en temps réel (18 décembre 2026)

### Ce qui a changé

L'agent d'appel ne travaille plus d'une traite :

1. **Transcription pendant que la personne parle** : à chaque petite pause (0,25 s), le morceau
   déjà dit part à la transcription ; quand elle s'arrête (`silence_ms`, 700 ms par défaut), il ne
   reste que le dernier morceau.
2. **Réponse du modèle en flux** : lue au fil de l'écriture (tous les services au format OpenAI,
   et Anthropic). Chaque phrase est lue à voix haute et jouée pendant que la suivante s'écrit.
3. **Coupure de parole** : la voix de la personne par-dessus l'agent (0,35 s) l'arrête aussitôt ;
   il écoute depuis son premier mot, et le modèle sait où il a été coupé (`barge_in`, activé par
   défaut).
4. **Mesure** : `agent_status` donne `reply_ms` (chaque réponse, la médiane, la pire) et
   `reply_steps_ms` (transcription, modèle, voix).
5. Les annotations du modèle de transcription (« [silence] », « (rires) », génériques de
   sous-titres inventés sur du bruit) sont retirées.

### Mesuré en réel (Instagram, PC de test : Intel i7-8565U, 4 cœurs, 2018)

| Étape | Temps |
|---|---|
| Transcription locale (whisper small) d'une phrase courte | **5,0 s** |
| Modèle jusqu'à la première phrase | 0,9 s |
| Voix de la première phrase | 0,4 s |
| **Total, de la fin de la phrase de la personne au premier son de l'agent** | **6,3 s** |

La coupure de parole a fonctionné pendant l'appel.

**Le goulot est la transcription locale** sur un processeur modeste. Avec une transcription en
ligne (Groq whisper-large-v3-turbo, Deepgram), elle tombe à quelques centaines de ms : le total
attendu est d'environ 1,5 s avec la chaîne actuelle. Un banc de réglages du modèle local (threads,
fenêtre d'analyse, modèle base contre small) tourne sur GitHub.

### Ce qui reste pour égaler les plateformes vocales

- Transcription en ligne en continu (Deepgram live, flux websocket) : les mots arrivent pendant
  qu'on parle, sans attendre les pauses.
- Détection de fin de tour par un modèle (comme Smart Turn de Pipecat) plutôt que par le silence.
- Voix en flux (premier son avant la fin de la synthèse de la phrase).
- Modèle parole-à-parole (OpenAI Realtime) en option.

## 18. Comparaison avec la concurrence (recherche du 18 décembre 2026)

Les sources ont été lues en ligne ; les latences annoncées sont celles des pages des éditeurs, non
vérifiées de façon indépendante.

| | mosaik-mcp | Unipile | Whapi / Green API | WATI / API WhatsApp officielle | Vapi / Retell / Bland (voix) |
|---|---|---|---|---|---|
| Réseaux | 6 (WhatsApp, Instagram, Messenger, Telegram, Signal, Discord) | LinkedIn, WhatsApp, Instagram, Messenger, Telegram, e-mail | WhatsApp (Green : + Telegram) | WhatsApp | téléphone |
| Où | local, sur l'ordinateur | cloud | cloud | cloud | cloud |
| Prix | Free / 12 € / 25 € par mois | 49 €/mois pour 10 comptes, puis 3 à 5 € par compte | ~35 $ par numéro | abonnement + facturation Meta au message | 0,05 à 0,14 $/min + modèle + voix |
| Appels avec agent IA | oui, avec le modèle de l'utilisateur | non | non | non | oui |
| Latence vocale annoncée | 6,3 s mesurés (transcription locale), ~1,5 s visé en ligne | – | – | – | ~400 à 800 ms |

**Ce que mosaik-mcp a en plus** : six réseaux personnels dans un seul outil local ; lecture
gratuite et illimitée ; pas de frais à la minute ni au message ; agent d'appel avec le modèle de
son choix ; transcription locale ; limites d'envoi, arrêt d'urgence et journal ; réponse
automatique aux appels entrants.

**Ce qui manque, par priorité** :
1. Temps de réponse des appels : transcription en ligne en continu, fin de tour par modèle.
2. Publier les temps mesurés (médiane, pire cas).
3. Binaires signés pour macOS et Windows.
4. Équipes : plusieurs utilisateurs, rôles.
5. Conformité : information sur l'enregistrement des appels et sur l'IA, RGPD.
6. Le risque de clients non officiels (bannissement), à dire clairement aux professionnels.
