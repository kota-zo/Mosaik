# Pub Reddit : Mosaik 1.0.0 beta 4.1

## Le lien à mettre dans la pub

Toujours la page web, jamais le fichier APK directement (Reddit refuse souvent les liens de
téléchargement direct, et la page choisit le bon fichier : Android, Windows ou Linux).

- Anglais : `https://kota-zo.github.io/Mosaik/?src=reddit&utm_campaign=beta41`
- Français : `https://kota-zo.github.io/Mosaik/fr/?src=reddit&utm_campaign=beta41fr`

`src` dit d'où vient le visiteur, `utm_campaign` quelle pub (15 caractères au plus, lettres,
chiffres, `-` `_` `.`). Une pub différente = une campagne différente (par exemple `beta41-a` et
`beta41-b` pour comparer deux textes). La page compte la visite, puis le téléchargement, même
s'il a lieu sur une autre page du site (la source est gardée pendant la visite).

## Textes

### Anglais (pub principale)

**Titre** (300 caractères au plus, le plus court marche mieux) :
> WhatsApp, Instagram, Messenger, Telegram, Discord, Signal, Snapchat and TikTok in one app

**Variante B** :
> I got tired of 8 messaging apps, so I built one inbox for all of them

**Texte** :
> Mosaik puts all your chats in one inbox on Android, Windows and Linux. Several accounts per
> network, calls, Snaps and stories included. It connects to each network straight from your
> device: no server of ours reads or relays your messages. No ads, no trackers. Free to start,
> more Premium days by inviting friends.
>
> Independent app, not affiliated with Meta, Snap, Telegram, Discord, Signal or TikTok.

**Bouton** : `Download` (ou `Learn More`).

### Français

**Titre** :
> WhatsApp, Instagram, Messenger, Telegram, Discord, Signal, Snapchat et TikTok dans une seule app

**Texte** :
> Mosaik réunit toutes vos discussions dans une seule boîte, sur Android, Windows et Linux.
> Plusieurs comptes par réseau, appels, Snaps et stories compris. Connexion directe depuis votre
> appareil : aucun serveur à nous ne lit ni ne relaie vos messages. Sans pub, sans traceur.
> Gratuit pour commencer, des jours de Premium en plus en invitant des amis.
>
> App indépendante, non affiliée à Meta, Snap, Telegram, Discord, Signal ou TikTok.

## Visuel

- Une vraie capture de l'app : `site/assets/screens/inbox.png` (la boîte avec tous les réseaux)
  est la plus parlante ; `accounts.png` pour la variante « plusieurs comptes ».
- Format conseillé par Reddit : 1200 × 628 (paysage) ou 1080 × 1350 (portrait, sur mobile).
- Pas de logos officiels des réseaux en grand dans le visuel : leurs noms dans le texte suffisent
  (règles des marques chez Reddit et chez les réseaux).

## Ciblage (pour commencer)

- Communautés : r/androidapps, r/Android, r/degoogle, r/privacy, r/selfhosted, r/linux, r/software
  (et r/france, r/Quebec pour la pub française).
- Centres d'intérêt : Technology, Mobile apps.
- Pays : commencer par ceux des langues de l'app (US, UK, CA, FR, CH, BE, DE, ES, IT, PT, BR).
- Budget : petit au départ (par exemple 10 à 20 par jour pendant 3 jours), puis garder la variante
  qui fait le plus de téléchargements, pas le plus de clics.

## Avant de lancer

1. Publier le hotfix (APK 1.0.0-beta.4.1 et desktop 0.2.1) : la page propose toujours la
   dernière version publiée.
2. Déployer le serveur (`server/license`, `wrangler deploy`) : sans lui, la page ne compte rien.
3. Publier le site (dossier `site/`, GitHub Pages) : le comptage des visites est dans
   `site/assets/download.js`.
4. (Facultatif) L'offre de Noël sur le premier mois : dans Stripe, Produits > Coupons, créer un
   coupon (par exemple -50 %), durée « Une fois » ; puis dans le `wrangler.toml` privé :
   `PROMO = '{"coupon": "<ID du coupon>", "plans": ["plus_monthly", "premium_monthly", "privacy_monthly"], "from": "2026-12-10", "until": "2026-12-31", "name": "christmas"}'`
   et `wrangler deploy`. L'app et le desktop (à partir de la 4.1 et de la 0.2.1) affichent
   alors « Offre de Noël · -50 % » sur les offres mensuelles, et Stripe l'applique au premier
   mois payé (aussi pour ceux qui ont une version plus ancienne, sans le badge). Dans la pub, on
   peut ajouter : « -50 % on your first month until December 31 ».

   Une autre offre plus tard (Nouvel An, Saint-Valentin…) se fait sans mettre l'app à jour :
   un autre coupon, d'autres dates, et un titre par langue, par exemple
   `"name": "newyear", "title": {"en": "New Year offer", "fr": "Offre du Nouvel An", "de": "Neujahrsangebot"}`.
   Une langue sans titre prend celui en anglais ; sans titre du tout, « Offre spéciale ».

   Sur plusieurs mois : un coupon de durée « Plusieurs mois » (par exemple 3 mois à -50 %),
   l'app dit alors « 4,95 CHF par mois les 3 premiers mois, puis 9,90 CHF par mois ». Pour pousser
   vers Premium, ne mettre que `"plans": ["premium_monthly"]`. Dans la pub : « Premium -50 % for
   3 months until December 31 ».
5. Ouvrir le lien de la pub une fois soi-même, puis vérifier qu'une visite `reddit:beta41`
   apparaît (requête ci-dessous).

## Lire les résultats

Analytics Engine de Cloudflare (dataset `mosaik_events`) :

```sql
SELECT blob1 AS evenement, blob2 AS source, blob6 AS systeme,
       SUM(_sample_interval * double1) AS n
FROM mosaik_events
WHERE startsWith(blob1, 'site_') AND timestamp > NOW() - INTERVAL '7' DAY
GROUP BY evenement, source, systeme
ORDER BY n DESC
FORMAT JSON
```

- `site_visit` : visites, `site_download` : boutons de téléchargement pressés.
- `source` : `reddit:beta41`, `direct`, `google`…
- Ensuite, dans l'app : `ref_welcome` (nouveaux téléphones par jour) et `dau` suivent la
  campagne ; l'APK venant de GitHub, l'app ne sait pas d'où vient chaque installation : on compare
  les jours avec et sans pub.
