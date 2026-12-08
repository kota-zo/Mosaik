# Renommer le serveur : `omnichat-license` → `mosaik`

L'adresse passe de `https://omnichat-license.mosaik-app.workers.dev` à
`https://mosaik.mosaik-app.workers.dev`, sans casser les anciennes installations.

## Le principe

- **Le serveur ne bouge pas.** `omnichat-license` continue de tout faire. Il garde :
  - les licences, les parrainages, les sièges et le relais du couplage ;
  - ses secrets ;
  - le cron.

  La beta 4 et les plus anciennes, ainsi que les liens d'invitation déjà partagés, continuent de
  l'utiliser.
- **Le nouveau nom est un relais.** `mosaik` (`server/license/proxy.js`) passe chaque requête
  telle quelle à `omnichat-license` par un « service binding ». Il n'a ni secret, ni données, ni
  cron. Il n'y a rien à recopier et rien ne peut être traité deux fois.
- **Les liens prennent le nom par lequel on est venu.** Le serveur connaît son autre adresse
  (`ORIGINS`). Une requête arrivée par `mosaik` reçoit des liens en `mosaik…` : paiement,
  invitation, CGU.
- **Les apps suivent seules.** Depuis la 4.1 (et le desktop 0.2.1), l'app lit un document signé
  qui dit où est le serveur (`tools/server-move.mjs`, moteur `server.rs`) et passe sur la nouvelle
  adresse sans mise à jour.

`tools/deploy-server.sh` déploie les deux. On modifie toujours la config du serveur
(`lab/secrets/license-wrangler.deploy-beta41.toml`) et rien d'autre.

## Étapes

Depuis la racine du dépôt, avec `lab/` à côté.

### 1. Déployer

```bash
tools/deploy-server.sh lab/secrets/license-wrangler.deploy-beta41.toml
```

### 2. Vérifier

```bash
curl -s https://mosaik.mosaik-app.workers.dev/plans | head -c 300
```

La réponse doit être la même que celle de l'ancienne adresse. Ouvrir aussi
`https://mosaik.mosaik-app.workers.dev/terms` dans le navigateur.

### 3. Dire aux apps où est le serveur

La clé privée des licences est celle du secret `SIGNING_KEY` du serveur. On la colle quand la
commande attend. Elle ne s'affiche pas et ne reste pas dans l'historique.

```bash
read -rs SIGNING_KEY && export SIGNING_KEY
```
```bash
node tools/server-move.mjs https://mosaik.mosaik-app.workers.dev wss://mosaik.mosaik-app.workers.dev > server.json && unset SIGNING_KEY
```
```bash
npx --yes wrangler@4 secret put WHERE_DOC --name omnichat-license < server.json
```

Ensuite, publier `server.json` à la racine de la branche `main` du dépôt public. Les apps 4.1 et
suivantes vérifient l'adresse environ une fois par semaine, et plus tôt si le serveur ne répond
pas.

### 4. Les adresses dans le dépôt (pour les prochaines versions)

```bash
git grep -l "omnichat-license.mosaik-app.workers.dev" | xargs sed -i 's#omnichat-license.mosaik-app.workers.dev#mosaik.mosaik-app.workers.dev#g'
```
```bash
sed -i 's#^LICENSE_SERVER=.*#LICENSE_SERVER=https://mosaik.mosaik-app.workers.dev#' lab/secrets/premium.env
```

Cela couvre :
- le relais par défaut du moteur ;
- le site ;
- les CGU et la politique de confidentialité de l'app ;
- le README.

Ensuite republier le site.

Le webhook Stripe peut rester sur l'ancienne adresse : c'est le même serveur.

## Plus tard : `mosaik.chat`

1. Ajouter un domaine personnalisé (par exemple `api.mosaik.chat`) au Worker `mosaik`.
2. Lancer `NEW_ORIGIN=https://api.mosaik.chat tools/deploy-server.sh …`. `ORIGINS` garde les
   adresses déjà là et ajoute la nouvelle.
3. Refaire les étapes 3 et 4 avec la nouvelle adresse. Le nouveau document a une date plus
   récente, donc les apps le suivent.
