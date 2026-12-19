# Vérification avant lancement (environ 15 minutes)

Faites chaque étape sur une machine ou un compte vierge, comme un nouvel utilisateur. Ne cochez
une étape que si elle s'est passée exactement comme décrit.

## 1. Installation (3 min)

```bash
npx -y mosaik-mcp setup
```

- [ ] Tous les textes sont dans la langue du système (essayez aussi une fois avec `LANG=en_US.UTF-8`).
- [ ] « Connecter vos comptes. Où ? » → **navigateur** : la page s'ouvre et liste les 6 réseaux (sans Snapchat ni TikTok).
- [ ] Le bouton « Ouvrir cette page sur votre téléphone » n'affiche un QR code qu'après un clic,
      et un clic sur le QR code l'agrandit.
- [ ] WhatsApp par code d'association : le code s'affiche. Une fois tapé sur le téléphone, la page
      et le terminal disent « ✓ Connecté à WhatsApp (votre nom) ».
- [ ] « Connecter un autre compte » ramène la liste, avec ✓ à côté de WhatsApp.
- [ ] Instagram : identifiant et mot de passe dans la page, puis le code demandé par Instagram ; la
      page affiche « ✓ Connecté à Instagram (votre nom) ». (Une fenêtre instagram.com ne s'ouvre que
      si Instagram demande une autre vérification.)
- [ ] Entrée dans le terminal : le bilan liste les comptes par nom, les applis où c'est ajouté et
      la commande `mosaik-mcp`.

## 2. Dans Claude Code ou Claude Desktop (3 min)

Redémarrez l'appli, puis demandez :

- [ ] « Quels sont mes derniers messages WhatsApp ? » → les bonnes discussions, sans erreur.
- [ ] « Trouve la conversation avec <quelqu'un> » → trouvée.
- [ ] « Envoie "test mosaik" à <vous> » → le message arrive (en Free, 1 des 15 envois d'essai).
- [ ] `mosaik-mcp doctor` dans un terminal : tout est vert.

## 3. Paiement (3 min, Stripe en mode réel)

- [ ] `mosaik-mcp upgrade` → Pro, mensuel → la page Stripe s'ouvre, avec les 7 jours gratuits.
- [ ] Payez, puis résiliez via `mosaik-mcp manage` : l'offre passe à « MCP Pro » en quelques
      secondes, sans clé à copier.
- [ ] `mosaik-mcp account` montre l'offre, la date et la clé pour l'appli Mosaik.

## 4. Automatisations et webhooks (MCP Agent, 3 min)

- [ ] Demandez « Fais une règle qui répond "Je te rappelle" aux messages WhatsApp après 18 h »,
      puis écrivez-vous depuis un autre téléphone : la réponse arrive, une seule fois.
- [ ] `mosaik-mcp webhook add https://webhook.site/<le vôtre>` puis recevez un message :
      l'événement arrive sur webhook.site, signé.
- [ ] `mosaik-mcp panic` : plus rien ne part. `mosaik-mcp resume` relance.

## 5. Agent d'appel (MCP Agent + un modèle réglé, 3 min)

- [ ] `mosaik-mcp voice set ai anthropic`, avec la clé dans `ANTHROPIC_API_KEY` (ou openai…).
- [ ] Enregistrez un court message d'accueil en WAV, puis demandez « Configure l'agent d'appel avec
      cet accueil : /chemin/accueil.wav, et réponds à mes appels WhatsApp après 15 secondes pour
      prendre un message ».
- [ ] Appelez-vous depuis un autre téléphone : ça sonne 15 s, l'accueil passe, l'agent répond à
      ce que vous dites, puis raccroche. `call agent_status` montre la transcription.

## 6. Désinstallation

- [ ] `mosaik-mcp daemon uninstall`, puis les étapes de désinstallation du README : plus rien ne
      tourne.

Pour chaque étape qui échoue, notez le message exact, le système et le réseau.
