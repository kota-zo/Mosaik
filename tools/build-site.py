#!/usr/bin/env python3
"""Writes Mosaik's web page (site/, served by GitHub Pages) from the texts below.

    python3 tools/build-site.py

One text per language: the pages, the FAQ's structured data (for search engines) and llms.txt
(for AI assistants) all come from it, so they never say different things. Screenshots are taken
from site/assets/screens/<name>.png (the page shows a lighter WebP copy, made here from it) and
the video from site/assets/video/mosaik.mp4 when they are there.
"""
import html
import json
import pathlib

ROOT = pathlib.Path(__file__).resolve().parent.parent
OUT = ROOT / "site"
BASE = "https://kota-zo.github.io/Mosaik"
REPO = "https://github.com/kota-zo/Mosaik"
DISCORD = "https://discord.gg/Nzz67Vp6ZQ"
LEGAL = "https://omnichat-license.mosaik-app.workers.dev/legal"
PRIVACY = "https://omnichat-license.mosaik-app.workers.dev/privacy"
TERMS = "https://omnichat-license.mosaik-app.workers.dev/terms"
NETWORKS = ["WhatsApp", "Instagram", "Messenger", "Snapchat", "Telegram", "Discord", "Signal", "TikTok"]

# Screenshots, in order: file name under site/assets/screens/, then its caption per language.
SCREENS = [
    ("inbox", {"en": "Every chat in one inbox", "fr": "Toutes les discussions dans une boîte"}),
    ("chat", {"en": "Each chat in its network's look", "fr": "Chaque discussion au style de son réseau"}),
    ("accounts", {"en": "Several accounts side by side", "fr": "Plusieurs comptes côte à côte"}),
    ("ghost-mode", {"en": "Ghost mode", "fr": "Mode fantôme"}),
]

T = {
    "en": {
        "lang": "en",
        "locale": "en_US",
        "title": "Mosaik: WhatsApp, Instagram, Snapchat and more in one Android app",
        "description": (
            "Mosaik puts WhatsApp, Instagram, Messenger, Snapchat, Telegram, Discord, Signal and TikTok "
            "messages in one Android app. It connects from your phone: no server reads your messages."
        ),
        "tagline": "All your messages. One app.",
        "lead": (
            "WhatsApp, Instagram, Messenger, Snapchat, Telegram, Discord, Signal and TikTok in one inbox "
            "on Android. Each network keeps its own look, or they all share Mosaik's. Your messages go "
            "from your phone to the network and nowhere else."
        ),
        "download": "Download for Android",
        "download_note": "Free · Android 10 or newer · 64-bit phone",
        "loading": "Looking for the latest version…",
        "version": "Version {v} · {size} MB",
        "source": "Source code",
        "nav_faq": "FAQ",
        "on_page": "On this page",
        "nav_privacy": "Privacy",
        "nav_lang": "Français",
        "screens_title": "A look inside",
        "video_title": "Mosaik in a few seconds",
        "eyebrow": "Android · Free · Source on GitHub",
        "head_a": "All your messages.",
        "head_b": "One app.",
        "secondary": "How it works",
        "story_title": "One app for every chat.",
        "story_sub": "Everything you already use, in one place, the way you like it.",
        "story": [
            ("One inbox", "Every chat from every network in one list. Filter by network, sort into folders, search everything at once.", "inbox"),
            ("Each network keeps its look", "Snapchat looks like Snapchat, WhatsApp like WhatsApp. Or give them all Mosaik's own look.", "chat"),
            ("Several accounts", "Personal and work side by side, on every network, each with its own list.", "accounts"),
            ("Ghost mode", "Read without read receipts, type without \"typing…\". With Premium, stories and Snaps unseen too.", "ghost-mode"),
        ],
        "statement_a": "Local.",
        "statement_b": "No server in the middle reads your messages. They go from your phone to the network, and nowhere else.",
        "facts": [
            ("On your phone", "Mosaik talks to each network straight from your phone. Messages are stored only there, encrypted."),
            ("Source on GitHub", "Every line of Mosaik can be read, built and checked by anyone."),
            ("No ads, no trackers", "Nothing in Mosaik shows ads or follows what you do."),
            ("Checked downloads", "Every APK is signed with the same key and comes with its SHA-256."),
        ],
        "networks_line": "Works with",
        "final_a": "Ready when you are.",
        "final_b": "Free, in under a minute.",
        "networks_title": "Works with",
        "plans_title": "Free, with optional plans",
        "plans": [
            ("Free", "Every network, chats, calls and search, one account per network, no ads."),
            ("Plus", "CHF 5.90 a month or CHF 49 a year: up to 3 accounts per network, scheduled messages, reminders, read without being seen."),
            ("Premium", "CHF 9.90 a month or CHF 89 a year: unlimited accounts, full ghost mode, saving media, voice messages to text, statistics."),
            ("Extra Privacy", "CHF 12.90 a month or CHF 119 a year: everything in Premium, links and photos cleaned of trackers, locked chats."),
        ],
        "plans_note": "Plans are bought inside the app. Prices may change; the app shows the current ones.",
        "disclaimer": (
            "Mosaik is not made by, affiliated with or endorsed by Meta, WhatsApp, Instagram, Messenger, "
            "Snap, Telegram, Discord, Signal or TikTok. Their names are only used to say which networks "
            "Mosaik connects to. Networks don't support unofficial apps: in rare cases they may limit an "
            "account that uses one."
        ),
        "footer_legal": "Legal notice",
        "footer_licence": "Licence",
        "faq_title": "Mosaik: questions and answers",
        "faq_description": "Answers about Mosaik, the Android app for WhatsApp, Instagram, Snapchat, Telegram, Discord, Signal, Messenger and TikTok: price, privacy, installation, accounts.",
        "faq": [
            ("What is Mosaik?",
             "Mosaik is an Android app that brings your messages from WhatsApp, Instagram, Messenger, Snapchat, Telegram, Discord, Signal and TikTok into one inbox. You read and answer every chat without switching apps."),
            ("Which messaging apps does Mosaik support?",
             "WhatsApp, Instagram, Messenger, Snapchat, Telegram, Discord, Signal and TikTok. You can connect one or all of them."),
            ("Can I use WhatsApp, Instagram and Snapchat in the same app?",
             "Yes. That is what Mosaik is for: your WhatsApp, Instagram and Snapchat chats, and those of the other networks you connect, show up in the same list, and each chat opens in the look of its network."),
            ("Is Mosaik free?",
             "Yes. The free version has every network, one account per network and no ads. Optional plans add features: Plus (CHF 5.90 a month or CHF 49 a year), Premium (CHF 9.90 a month or CHF 89 a year) and Extra Privacy (CHF 12.90 a month or CHF 119 a year)."),
            ("Can Mosaik read my messages?",
             "No. Mosaik connects to each network directly from your phone, as the network's own app or website does. Your messages are stored only on your phone. Mosaik has no messaging server, so it never receives, reads or keeps your messages."),
            ("Where are my messages stored?",
             "In Mosaik's private storage on your phone, encrypted. Mosaik's only server is the licence server for paid plans; it never receives messages."),
            ("Is Mosaik safe to use?",
             "Your messages stay between your phone and each network, and Mosaik's source code can be read on GitHub. Networks don't officially support third-party apps, so in rare cases a network may limit an account that uses one. If an account matters a lot to you, try Mosaik with a secondary account first."),
            ("Can my account be banned for using Mosaik?",
             "It is rare, but possible: networks don't support unofficial apps and may limit an account that uses one. Mosaik connects the way each network's web or desktop client does, to keep that risk low. Use a secondary account if yours matters a lot to you."),
            ("Can I use several accounts of the same network?",
             "Yes, with a plan: up to 3 accounts per network with Plus, and as many as you like with Premium and Extra Privacy. The free version has one account per network."),
            ("Can I read messages without the sender knowing?",
             "Yes, with Plus or Premium. Ghost mode hides read receipts and \"typing…\" on WhatsApp, Instagram, Snapchat, Telegram and Discord. Premium also watches stories unseen and opens Snaps and view-once media without telling the sender."),
            ("How do I install Mosaik?",
             "Download the APK from this page or from the GitHub releases, open it on your phone and allow the install when Android asks. Mosaik needs Android 10 or newer on a 64-bit phone. Then connect the networks you use from Mosaik's settings."),
            ("Is Mosaik on Google Play?",
             "Not yet. For now Mosaik is installed from its APK, published on GitHub. Mosaik offers its next versions itself, in Settings, About Mosaik."),
            ("How do I know the APK is genuine?",
             "Download it only from this page or from github.com/kota-zo/Mosaik. Each release lists the APK's SHA-256, which you can compare with the file you downloaded."),
            ("Is Mosaik open source?",
             "Mosaik's source code is public on GitHub, under the PolyForm Shield License 1.0.0: you may read it, build it, change it and reuse it for any purpose, except to make a product that competes with Mosaik."),
            ("Can I get Premium for free?",
             "Yes, by inviting friends: every friend who starts using Mosaik with your invitation gives you days of Premium, and them too. Settings, Invite friends."),
            ("Is there a Mosaik for iPhone or computer?",
             "Mosaik is for Android. A version for Linux and Windows computers is being built. There is no iPhone version."),
            ("Is Mosaik like Beeper?",
             "Both bring several messaging networks into one app. Mosaik is independent and needs no Mosaik account and no server in between: it runs on your Android phone, connects to each network itself and keeps your messages there."),
            ("Which languages is Mosaik in?",
             "English, French, German, Spanish, Italian and Portuguese."),
            ("Is Mosaik made by Meta, WhatsApp or Snapchat?",
             "No. Mosaik is an independent app, not affiliated with or endorsed by Meta, WhatsApp, Instagram, Messenger, Snap, Telegram, Discord, Signal or TikTok."),
            ("Where can I get help or suggest an idea?",
             "In the app: Settings, Report a problem or Suggest an idea. Or on Mosaik's Discord server."),
        ],
        "privacy_title": "Mosaik and your privacy",
        "privacy_description": "How Mosaik handles your data: messages stay on your phone, no messaging server, no ads, no trackers.",
        "privacy": [
            ("Your messages stay on your phone",
             "Mosaik connects to each network directly from your phone, as the network's own app or website would. Messages, contacts, photos, calls, logins and encryption keys go only between your phone and that network, and are stored only on your phone."),
            ("No messaging server",
             "Mosaik has no server that relays messages. It cannot receive, read or keep them."),
            ("What the networks receive",
             "When you connect an account, Mosaik sends that network what its own app would: your login, what you send, and read receipts and online status unless ghost mode hides them. Each network handles this under its own privacy policy."),
            ("What Mosaik receives",
             "Only for paid plans: your licence key, the plan and its end date, the e-mail address Stripe gives for the payment, and a random install code. Payments are handled by Stripe; Mosaik never sees card numbers. If you choose to send a problem report or an idea, Mosaik receives what you wrote. Anonymous usage counts (how many people use which screen, never what they write) can be turned off in Settings."),
            ("No ads, no trackers",
             "Mosaik shows no ads and contains no advertising or tracking libraries. Messages, contacts and photos are never collected."),
        ],
        "privacy_full": "The full privacy policy:",
        "privacy_link": "Privacy policy",
        "footer_terms": "Terms",
        "back": "Back to Mosaik",
        "not_found": "This page doesn't exist.",
    },
    "fr": {
        "lang": "fr",
        "locale": "fr_FR",
        "title": "Mosaik : WhatsApp, Instagram, Snapchat et plus dans une seule app Android",
        "description": (
            "Mosaik réunit vos messages WhatsApp, Instagram, Messenger, Snapchat, Telegram, Discord, Signal "
            "et TikTok dans une seule app Android. Connexion depuis votre téléphone : aucun serveur ne lit vos messages."
        ),
        "tagline": "Tous vos messages. Une seule app.",
        "lead": (
            "WhatsApp, Instagram, Messenger, Snapchat, Telegram, Discord, Signal et TikTok dans une seule "
            "boîte de réception sur Android. Chaque réseau garde son style, ou tous prennent celui de Mosaik. "
            "Vos messages vont de votre téléphone au réseau, et nulle part ailleurs."
        ),
        "download": "Télécharger pour Android",
        "download_note": "Gratuit · Android 10 ou plus récent · téléphone 64 bits",
        "loading": "Recherche de la dernière version…",
        "version": "Version {v} · {size} Mo",
        "source": "Code source",
        "nav_faq": "Questions",
        "on_page": "Sur cette page",
        "nav_privacy": "Confidentialité",
        "nav_lang": "English",
        "screens_title": "Aperçu",
        "video_title": "Mosaik en quelques secondes",
        "eyebrow": "Android · Gratuit · Code source sur GitHub",
        "head_a": "Tous vos messages.",
        "head_b": "Une seule app.",
        "secondary": "Comment ça marche",
        "story_title": "Une app pour toutes vos discussions.",
        "story_sub": "Tout ce que vous utilisez déjà, au même endroit, comme vous l'aimez.",
        "story": [
            ("Une seule boîte", "Toutes les discussions de tous les réseaux dans une liste. Filtrez par réseau, rangez dans des dossiers, cherchez partout à la fois.", "inbox"),
            ("Chaque réseau garde son style", "Snapchat ressemble à Snapchat, WhatsApp à WhatsApp. Ou donnez-leur à tous le style de Mosaik.", "chat"),
            ("Plusieurs comptes", "Perso et travail côte à côte, sur chaque réseau, chacun avec sa liste.", "accounts"),
            ("Mode fantôme", "Lire sans accusé de lecture, écrire sans « en train d'écrire ». Avec Premium, stories et Snaps sans être vu.", "ghost-mode"),
        ],
        "statement_a": "Local.",
        "statement_b": "Aucun serveur au milieu ne lit vos messages. Ils vont de votre téléphone au réseau, et nulle part ailleurs.",
        "facts": [
            ("Sur votre téléphone", "Mosaik parle à chaque réseau directement depuis votre téléphone. Les messages ne sont enregistrés que là, chiffrés."),
            ("Code source sur GitHub", "Chaque ligne de Mosaik peut être lue, compilée et vérifiée par tous."),
            ("Pas de pub, pas de traceur", "Rien dans Mosaik n'affiche de publicité ni ne suit ce que vous faites."),
            ("Téléchargements vérifiables", "Chaque APK est signé avec la même clé et donné avec son SHA-256."),
        ],
        "networks_line": "Fonctionne avec",
        "final_a": "Prêt quand vous l'êtes.",
        "final_b": "Gratuit, en moins d'une minute.",
        "networks_title": "Fonctionne avec",
        "plans_title": "Gratuit, avec des offres en option",
        "plans": [
            ("Gratuit", "Tous les réseaux, discussions, appels et recherche, un compte par réseau, sans publicité."),
            ("Plus", "5,90 CHF par mois ou 49 CHF par an : jusqu'à 3 comptes par réseau, messages programmés, rappels, lire sans être vu."),
            ("Premium", "9,90 CHF par mois ou 89 CHF par an : comptes illimités, mode fantôme complet, enregistrement des médias, messages vocaux en texte, statistiques."),
            ("Extra Privacy", "12,90 CHF par mois ou 119 CHF par an : tout Premium, liens et photos nettoyés des traceurs, discussions verrouillées."),
        ],
        "plans_note": "Les offres s'achètent dans l'app. Les prix peuvent changer ; l'app affiche les prix actuels.",
        "disclaimer": (
            "Mosaik n'est ni fait par Meta, WhatsApp, Instagram, Messenger, Snap, Telegram, Discord, Signal "
            "ou TikTok, ni affilié à eux, ni approuvé par eux. Leurs noms servent seulement à dire à quels "
            "réseaux Mosaik se connecte. Les réseaux n'acceptent pas les apps non officielles : dans de rares "
            "cas, ils peuvent limiter un compte qui en utilise une."
        ),
        "footer_legal": "Mentions légales",
        "footer_licence": "Licence",
        "faq_title": "Mosaik : questions et réponses",
        "faq_description": "Réponses sur Mosaik, l'app Android pour WhatsApp, Instagram, Snapchat, Telegram, Discord, Signal, Messenger et TikTok : prix, confidentialité, installation, comptes.",
        "faq": [
            ("Qu'est-ce que Mosaik ?",
             "Mosaik est une app Android qui réunit vos messages WhatsApp, Instagram, Messenger, Snapchat, Telegram, Discord, Signal et TikTok dans une seule boîte de réception. Vous lisez et répondez à toutes vos discussions sans changer d'app."),
            ("Quelles messageries Mosaik prend-il en charge ?",
             "WhatsApp, Instagram, Messenger, Snapchat, Telegram, Discord, Signal et TikTok. Vous pouvez en connecter un seul ou tous."),
            ("Peut-on utiliser WhatsApp, Instagram et Snapchat dans la même app ?",
             "Oui. C'est le but de Mosaik : vos discussions WhatsApp, Instagram et Snapchat, et celles des autres réseaux connectés, apparaissent dans la même liste, et chaque discussion s'ouvre avec le style de son réseau."),
            ("Mosaik est-il gratuit ?",
             "Oui. La version gratuite a tous les réseaux, un compte par réseau et aucune publicité. Des offres en option ajoutent des fonctions : Plus (5,90 CHF par mois ou 49 CHF par an), Premium (9,90 CHF par mois ou 89 CHF par an) et Extra Privacy (12,90 CHF par mois ou 119 CHF par an)."),
            ("Mosaik peut-il lire mes messages ?",
             "Non. Mosaik se connecte à chaque réseau directement depuis votre téléphone, comme l'app ou le site du réseau. Vos messages sont enregistrés uniquement sur votre téléphone. Mosaik n'a pas de serveur de messagerie : il ne reçoit, ne lit et ne garde jamais vos messages."),
            ("Où sont enregistrés mes messages ?",
             "Dans l'espace privé de Mosaik sur votre téléphone, chiffrés. Le seul serveur de Mosaik est celui des licences pour les offres payantes ; il ne reçoit jamais de messages."),
            ("Mosaik est-il sûr ?",
             "Vos messages restent entre votre téléphone et chaque réseau, et le code source de Mosaik est lisible sur GitHub. Les réseaux n'acceptent pas officiellement les apps tierces : dans de rares cas, un réseau peut limiter un compte qui en utilise une. Si un compte compte beaucoup pour vous, essayez d'abord Mosaik avec un compte secondaire."),
            ("Mon compte peut-il être banni si j'utilise Mosaik ?",
             "C'est rare, mais possible : les réseaux n'acceptent pas les apps non officielles et peuvent limiter un compte qui en utilise une. Mosaik se connecte comme le client web ou ordinateur de chaque réseau, pour garder ce risque faible. Utilisez un compte secondaire si le vôtre compte beaucoup pour vous."),
            ("Peut-on avoir plusieurs comptes du même réseau ?",
             "Oui, avec une offre : jusqu'à 3 comptes par réseau avec Plus, autant que vous voulez avec Premium et Extra Privacy. La version gratuite a un compte par réseau."),
            ("Peut-on lire les messages sans que l'autre le sache ?",
             "Oui, avec Plus ou Premium. Le mode fantôme masque les accusés de lecture et « en train d'écrire » sur WhatsApp, Instagram, Snapchat, Telegram et Discord. Premium permet aussi de regarder les stories sans être vu et d'ouvrir les Snaps et les médias à vue unique sans prévenir l'expéditeur."),
            ("Comment installer Mosaik ?",
             "Téléchargez l'APK depuis cette page ou depuis les releases GitHub, ouvrez-le sur votre téléphone et autorisez l'installation quand Android le demande. Mosaik demande Android 10 ou plus récent sur un téléphone 64 bits. Connectez ensuite vos réseaux depuis les réglages de Mosaik."),
            ("Mosaik est-il sur Google Play ?",
             "Pas encore. Pour l'instant, Mosaik s'installe avec son APK, publié sur GitHub. Mosaik propose lui-même ses nouvelles versions, dans Réglages, À propos de Mosaik."),
            ("Comment savoir si l'APK est authentique ?",
             "Téléchargez-le seulement depuis cette page ou depuis github.com/kota-zo/Mosaik. Chaque release donne le SHA-256 de l'APK, à comparer avec le fichier téléchargé."),
            ("Mosaik est-il open source ?",
             "Le code source de Mosaik est public sur GitHub, sous licence PolyForm Shield 1.0.0 : vous pouvez le lire, le compiler, le modifier et le réutiliser pour tout usage, sauf pour faire un produit concurrent de Mosaik."),
            ("Peut-on avoir Premium gratuitement ?",
             "Oui, en invitant des amis : chaque ami qui commence à utiliser Mosaik avec votre invitation vous donne des jours de Premium, à lui aussi. Réglages, Inviter des amis."),
            ("Y a-t-il Mosaik pour iPhone ou ordinateur ?",
             "Mosaik est fait pour Android. Une version pour ordinateurs Linux et Windows est en préparation. Il n'y a pas de version iPhone."),
            ("Mosaik est-il comme Beeper ?",
             "Les deux réunissent plusieurs messageries dans une app. Mosaik est indépendant et ne demande ni compte Mosaik ni serveur au milieu : il tourne sur votre téléphone Android, se connecte lui-même à chaque réseau et y garde vos messages."),
            ("En quelles langues est Mosaik ?",
             "Français, anglais, allemand, espagnol, italien et portugais."),
            ("Mosaik est-il fait par Meta, WhatsApp ou Snapchat ?",
             "Non. Mosaik est une app indépendante, ni affiliée à Meta, WhatsApp, Instagram, Messenger, Snap, Telegram, Discord, Signal ou TikTok, ni approuvée par eux."),
            ("Où trouver de l'aide ou proposer une idée ?",
             "Dans l'app : Réglages, Signaler un problème ou Proposer une idée. Ou sur le serveur Discord de Mosaik."),
        ],
        "privacy_title": "Mosaik et votre vie privée",
        "privacy_description": "Comment Mosaik traite vos données : messages sur votre téléphone, pas de serveur de messagerie, pas de publicité, pas de traceur.",
        "privacy": [
            ("Vos messages restent sur votre téléphone",
             "Mosaik se connecte à chaque réseau directement depuis votre téléphone, comme l'app ou le site du réseau. Messages, contacts, photos, appels, identifiants et clés de chiffrement passent seulement entre votre téléphone et ce réseau, et ne sont enregistrés que sur votre téléphone."),
            ("Pas de serveur de messagerie",
             "Mosaik n'a aucun serveur qui relaie les messages. Il ne peut ni les recevoir, ni les lire, ni les garder."),
            ("Ce que reçoivent les réseaux",
             "Quand vous connectez un compte, Mosaik envoie à ce réseau ce que son app enverrait : vos identifiants, ce que vous envoyez, et les accusés de lecture et le statut en ligne sauf si le mode fantôme les masque. Chaque réseau les traite selon sa propre politique."),
            ("Ce que reçoit Mosaik",
             "Seulement pour les offres payantes : votre clé de licence, l'offre et sa date de fin, l'adresse e-mail donnée par Stripe pour le paiement, et un code d'installation tiré au hasard. Les paiements passent par Stripe ; Mosaik ne voit jamais les numéros de carte. Si vous choisissez d'envoyer un signalement ou une idée, Mosaik reçoit ce que vous avez écrit. Les statistiques d'usage anonymes (combien de personnes utilisent quel écran, jamais ce qu'elles écrivent) se désactivent dans les réglages."),
            ("Pas de publicité, pas de traceur",
             "Mosaik n'affiche aucune publicité et ne contient aucune bibliothèque de publicité ou de suivi. Les messages, contacts et photos ne sont jamais collectés."),
        ],
        "privacy_full": "La politique de confidentialité complète :",
        "privacy_link": "Politique de confidentialité",
        "footer_terms": "Conditions",
        "back": "Retour à Mosaik",
        "not_found": "Cette page n'existe pas.",
    },
}

PAGES = {"home": "", "faq": "faq/", "privacy": "privacy/"}


def url(lang: str, page: str) -> str:
    return f"{BASE}/{'' if lang == 'en' else 'fr/'}{PAGES[page]}"


def rel(depth: int) -> str:
    return "../" * depth or "./"


def e(s: str) -> str:
    return html.escape(s, quote=True)


def head(t: dict, page: str, title: str, description: str, depth: int, ld: list) -> str:
    alts = "".join(
        f'<link rel="alternate" hreflang="{l}" href="{url(l, page)}">' for l in ("en", "fr")
    ) + f'<link rel="alternate" hreflang="x-default" href="{url("en", page)}">'
    r = rel(depth)
    lds = "".join(f'<script type="application/ld+json">{json.dumps(x, ensure_ascii=False)}</script>' for x in ld)
    return f"""<!DOCTYPE html>
<html lang="{t['lang']}">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{e(title)}</title>
<meta name="description" content="{e(description)}">
<link rel="canonical" href="{url(t['lang'], page)}">
{alts}
<meta property="og:type" content="website">
<meta property="og:site_name" content="Mosaik">
<meta property="og:locale" content="{t['locale']}">
<meta property="og:title" content="{e(title)}">
<meta property="og:description" content="{e(description)}">
<meta property="og:url" content="{url(t['lang'], page)}">
<meta property="og:image" content="{BASE}/assets/social-preview.png">
<meta name="twitter:card" content="summary_large_image">
<meta name="theme-color" content="#08090a">
<link rel="icon" href="{r}assets/icon.png" type="image/png">
<link rel="apple-touch-icon" href="{r}assets/icon.png">
<link rel="stylesheet" href="{r}assets/style.css?{stamp('style.css')}">
<script>document.documentElement.classList.add("js");setTimeout(function(){{if(!window.mosaikMotion)document.documentElement.classList.remove("js")}},3000)</script>
{lds}
</head>
<body>
"""


def nav(t: dict, page: str, depth: int) -> str:
    r = rel(depth)
    other = "fr" if t["lang"] == "en" else "en"
    home = r if t["lang"] == "en" else f"{r}fr/"
    cur = lambda p: ' aria-current="page"' if p == page else ""
    return f"""<header class="bar">
<a class="brand" href="{home}"><img src="{r}assets/icon.png" alt="" width="26" height="26"><span>Mosaik</span></a>
<nav class="pill" aria-label="Mosaik">
<a href="{home}"{cur('home')}>{e('Mosaik')}</a>
<a href="{home}faq/"{cur('faq')}>{e(t['nav_faq'])}</a>
<a href="{home}privacy/"{cur('privacy')}>{e(t['nav_privacy'])}</a>
<a href="{REPO}">GitHub</a>
</nav>
<a class="lang" href="{url(other, page)}" hreflang="{other}" lang="{other}" aria-label="{e(t['nav_lang'])}"><span class="long">{e(t['nav_lang'])}</span><span class="short">{other.upper()}</span></a>
</header>
"""


ARROW = '<svg viewBox="0 0 24 24" width="18" height="18" aria-hidden="true"><path fill="currentColor" d="M12 3a1 1 0 0 1 1 1v9.6l3.3-3.3a1 1 0 1 1 1.4 1.4l-5 5a1 1 0 0 1-1.4 0l-5-5a1 1 0 1 1 1.4-1.4l3.3 3.3V4a1 1 0 0 1 1-1zM5 19h14a1 1 0 1 1 0 2H5a1 1 0 1 1 0-2z"/></svg>'


def download_button(t: dict, secondary: str = "") -> str:
    second = f'<a class="ghost" href="{secondary}">{e(t["secondary"])}</a>' if secondary else ""
    return f"""<div class="download" data-version="{e(t['version'])}" data-loading="{e(t['loading'])}">
<div class="buttons"><a class="button" href="{REPO}/releases" data-apk>{ARROW}{e(t['download'])}</a>{second}</div>
<p class="note">{e(t['download_note'])}</p>
<p class="note version" data-label></p>
</div>
"""


def footer(t: dict, depth: int) -> str:
    r = rel(depth)
    return f"""<footer class="section">
<p class="disclaimer">{e(t['disclaimer'])}</p>
<p class="links"><a href="{REPO}">GitHub</a><a href="{DISCORD}">Discord</a><a href="{REPO}/blob/main/LICENSE">{e(t['footer_licence'])}</a><a href="{TERMS}">{e(t['footer_terms'])}</a><a href="{PRIVACY}">{e(t['privacy_link'])}</a><a href="{LEGAL}" rel="nofollow">{e(t['footer_legal'])}</a></p>
</footer>
</div>
<script src="{r}assets/download.js?{stamp('download.js')}" defer></script>
<script src="{r}assets/motion.js?{stamp('motion.js')}" defer></script>
</body>
</html>
"""


def app_ld(t: dict) -> dict:
    return {
        "@context": "https://schema.org",
        "@type": "MobileApplication",
        "name": "Mosaik",
        "description": t["description"],
        "url": url(t["lang"], "home"),
        "image": f"{BASE}/assets/icon.png",
        "screenshot": [f"{BASE}/assets/screens/{n}.png" for n, _ in SCREENS],
        "operatingSystem": "Android 10 or newer",
        "applicationCategory": "CommunicationApplication",
        "inLanguage": ["en", "fr", "de", "es", "it", "pt"],
        "downloadUrl": f"{BASE}/download/",
        "softwareHelp": url(t["lang"], "faq"),
        "license": f"{REPO}/blob/main/LICENSE",
        "privacyPolicy": PRIVACY,
        "offers": [
            {"@type": "Offer", "name": "Free", "price": "0", "priceCurrency": "CHF"},
            {"@type": "Offer", "name": "Plus", "price": "5.90", "priceCurrency": "CHF"},
            {"@type": "Offer", "name": "Premium", "price": "9.90", "priceCurrency": "CHF"},
            {"@type": "Offer", "name": "Extra Privacy", "price": "12.90", "priceCurrency": "CHF"},
        ],
    }


def faq_ld(t: dict) -> dict:
    return {
        "@context": "https://schema.org",
        "@type": "FAQPage",
        "inLanguage": t["lang"],
        "mainEntity": [
            {"@type": "Question", "name": q, "acceptedAnswer": {"@type": "Answer", "text": a}}
            for q, a in t["faq"]
        ],
    }


def caption(t: dict, name: str) -> str:
    return next((c[t["lang"]] for n, c in SCREENS if n == name), "")


def device(t: dict, depth: int, names: list, cls: str = "") -> str:
    r = rel(depth)
    imgs = "".join(
        f'<img src="{r}assets/screens/{n}.webp" alt="{e(caption(t, n))}" width="540" height="960" data-screen="{n}"{" class=\"on\"" if i == 0 else ""}{"" if i == 0 else " loading=\"lazy\""}>'
        for i, n in enumerate(names)
    )
    return f'<div class="device {cls}"><div class="glass">{imgs}</div></div>'


def video(t: dict, depth: int) -> str:
    r = rel(depth)
    if not (OUT / "assets" / "video" / "mosaik.mp4").exists():
        return ""
    poster = f' poster="{r}assets/video/poster.jpg"' if (OUT / "assets" / "video" / "poster.jpg").exists() else ""
    return f"""<section class="section video" aria-labelledby="video-title">
<h2 id="video-title" class="title reveal">{e(t['video_title'])}</h2>
<div class="frame reveal"><video controls muted playsinline preload="none"{poster}><source src="{r}assets/video/mosaik.mp4" type="video/mp4"></video></div>
</section>
"""


def home(t: dict) -> str:
    depth = 0 if t["lang"] == "en" else 1
    home_url = rel(depth) if t["lang"] == "en" else f"{rel(depth)}fr/"
    nets = "".join(f"<li>{e(n)}</li>" for n in NETWORKS)
    steps = "".join(
        f'<li class="step" data-screen="{n}"><span class="num">0{i + 1}</span><h3>{e(a)}</h3><p>{e(b)}</p></li>'
        for i, (a, b, n) in enumerate(t["story"])
    )
    facts = "".join(f'<li class="reveal"><h3>{e(a)}</h3><p>{e(b)}</p></li>' for a, b in t["facts"])
    plans = "".join(f'<li class="reveal"><h3>{e(a)}</h3><p>{e(b)}</p></li>' for a, b in t["plans"])
    faq_short = "".join(f"<details class=\"reveal\"><summary>{e(q)}</summary><div><p>{e(a)}</p></div></details>" for q, a in t["faq"][:6])
    words = lambda text, dim: "".join(f'<span class="w{" dim lw" if dim else ""}">{e(w)}</span> ' for w in text.split())
    # Words that light up one after another as the page scrolls (grey without the script).
    lit = lambda text: '<span class="dim">' + " ".join(f'<span class="lw">{e(w)}</span>' for w in text.split()) + "</span>"
    return (
        head(t, "home", t["title"], t["description"], depth, [app_ld(t), faq_ld(t)])
        + '<div class="page-frame">\n'
        + nav(t, "home", depth)
        + f"""<main>
<section class="hero">
<p class="eyebrow reveal">{e(t['eyebrow'])}</p>
<h1 class="headline lit" data-lit="top">{words(t['head_a'], False)}{words(t['head_b'], True)}</h1>
<p class="lead reveal">{e(t['lead'])}</p>
<div class="reveal">{download_button(t, '#story')}</div>
{device(t, depth, ['inbox'], 'hero-device reveal')}
</section>
<section class="section networks" aria-label="{e(t['networks_line'])}">
<p class="kicker reveal">{e(t['networks_line'])}</p>
<ul class="names reveal">{nets}</ul>
</section>
<section class="section story" id="story" aria-labelledby="story-title">
<h2 id="story-title" class="title lit reveal">{e(t['story_title'])} {lit(t['story_sub'])}</h2>
<div class="story-grid">
<ol class="steps">{steps}</ol>
<div class="sticky">{device(t, depth, [n for _, _, n in t['story']], 'story-device')}</div>
</div>
</section>
<section class="section statement">
<h2 class="title big lit reveal">{e(t['statement_a'])} {lit(t['statement_b'])}</h2>
<ul class="cells">{facts}</ul>
</section>
{video(t, depth)}<section class="section plans" aria-labelledby="plans-title">
<h2 id="plans-title" class="title reveal">{e(t['plans_title'])}</h2>
<ul class="cells four">{plans}</ul>
<p class="note center reveal">{e(t['plans_note'])}</p>
</section>
<section class="section faq" aria-labelledby="faq-title">
<h2 id="faq-title" class="title reveal">{e(t['nav_faq'])}</h2>
<div class="accordion">{faq_short}</div>
<p class="center reveal"><a class="more" href="{home_url}faq/">{e(t['faq_title'])} →</a></p>
</section>
<section class="section final">
<h2 class="title big lit reveal">{e(t['final_a'])} {lit(t['final_b'])}</h2>
<div class="reveal">{download_button(t)}</div>
</section>
</main>
"""
        + footer(t, depth)
    )


def slug(text: str) -> str:
    import re as _re
    import unicodedata
    plain = unicodedata.normalize("NFKD", text).encode("ascii", "ignore").decode()
    return _re.sub(r"[^a-z0-9]+", "-", plain.lower()).strip("-")[:60]


def docs(t: dict, page: str, title: str, description: str, items: list, ld: list, after: str) -> str:
    depth = 1 if t["lang"] == "en" else 2
    side = "".join(f'<li><a href="#{slug(a)}">{e(a)}</a></li>' for a, _ in items)
    body = "".join(f'<article id="{slug(a)}" class="reveal"><h2>{e(a)}</h2><p>{e(b)}</p></article>' for a, b in items)
    return (
        head(t, page, title, description, depth, ld)
        + '<div class="page-frame">\n'
        + nav(t, page, depth)
        + f"""<div class="docs">
<aside class="side"><p class="kicker">{e(t['on_page'])}</p><ul>{side}</ul></aside>
<main class="doc">
<p class="eyebrow reveal">Mosaik</p>
<h1 class="doc-title reveal">{e(title)}</h1>
<p class="lead reveal">{e(description)}</p>
{body}
{after}
</main>
</div>
"""
        + footer(t, depth)
    )


def faq(t: dict) -> str:
    return docs(t, "faq", t["faq_title"], t["faq_description"], t["faq"], [faq_ld(t)], f'<div class="reveal end">{download_button(t)}</div>')


def privacy(t: dict) -> str:
    after = f'<p class="note reveal">{e(t["privacy_full"])} <a href="{PRIVACY}">{e(t["privacy_link"])}</a></p>'
    return docs(t, "privacy", t["privacy_title"], t["privacy_description"], t["privacy"], [], after)


def download_page() -> str:
    # Sends straight to the newest published APK (drafts are never public); the releases page
    # if GitHub can't be asked.
    return f"""<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="robots" content="noindex">
<title>Download Mosaik</title>
<link rel="canonical" href="{BASE}/">
<link rel="icon" href="../assets/icon.png" type="image/png">
<link rel="stylesheet" href="../assets/style.css?{stamp('style.css')}">
</head>
<body>
<main class="page center">
<img src="../assets/icon.png" alt="Mosaik" width="96" height="96">
<h1>Mosaik</h1>
<p data-status>Starting the download…</p>
<p><a href="{REPO}/releases">GitHub releases</a></p>
</main>
<script src="../assets/download.js?{stamp('download.js')}"></script>
<script>mosaikLatest().then(a => {{ if (a) location.replace(a.url); else document.querySelector("[data-status]").textContent = "Open the releases to download Mosaik."; }});</script>
</body>
</html>
"""


def not_found() -> str:
    return f"""<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="robots" content="noindex">
<title>Mosaik</title>
<link rel="icon" href="/Mosaik/assets/icon.png" type="image/png">
<link rel="stylesheet" href="/Mosaik/assets/style.css?{stamp('style.css')}">
</head>
<body>
<main class="page center">
<img src="/Mosaik/assets/icon.png" alt="Mosaik" width="96" height="96">
<h1>{e(T['en']['not_found'])}</h1>
<p><a href="/Mosaik/">{e(T['en']['back'])}</a> · <a href="/Mosaik/fr/">{e(T['fr']['back'])}</a></p>
</main>
</body>
</html>
"""


def llms() -> str:
    t = T["en"]
    lines = [
        "# Mosaik",
        "",
        f"> {t['description']}",
        "",
        "Mosaik is an independent Android app (not affiliated with Meta, Snap, Telegram, Discord, Signal or TikTok) "
        "that puts the chats of several messaging networks in one inbox. Messages stay on the phone; Mosaik has no "
        "messaging server.",
        "",
        "- Networks: " + ", ".join(NETWORKS),
        "- Platform: Android 10 or newer, 64-bit phones. Installed from its APK (not on Google Play yet). No iPhone version; Linux and Windows versions are being built.",
        "- Price: free (one account per network, no ads); optional Plus, Premium and Extra Privacy plans.",
        "- Languages: English, French, German, Spanish, Italian, Portuguese.",
        f"- Download: {BASE}/download/",
        f"- Source code: {REPO} (PolyForm Shield 1.0.0)",
        f"- Privacy policy: {PRIVACY}",
        "",
        "## Pages",
        "",
        f"- [Home]({url('en', 'home')}): what Mosaik does, networks, plans",
        f"- [FAQ]({url('en', 'faq')}): questions and answers",
        f"- [Privacy]({url('en', 'privacy')}): how data is handled",
        f"- [Accueil (français)]({url('fr', 'home')})",
        f"- [Questions (français)]({url('fr', 'faq')})",
        "",
        "## Questions and answers",
        "",
    ]
    for q, a in t["faq"]:
        lines += [f"### {q}", "", a, ""]
    return "\n".join(lines)


def sitemap() -> str:
    entries = []
    for page in PAGES:
        alts = "".join(f'<xhtml:link rel="alternate" hreflang="{l}" href="{url(l, page)}"/>' for l in ("en", "fr"))
        for lang in ("en", "fr"):
            entries.append(f"<url><loc>{url(lang, page)}</loc>{alts}</url>")
    return (
        '<?xml version="1.0" encoding="UTF-8"?>\n'
        '<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9" xmlns:xhtml="http://www.w3.org/1999/xhtml">\n'
        + "\n".join(entries)
        + "\n</urlset>\n"
    )


def write(path: str, text: str) -> None:
    p = OUT / path
    p.parent.mkdir(parents=True, exist_ok=True)
    p.write_text(text, encoding="utf-8")


def stamp(name: str) -> str:
    """A few characters of the file's hash: a changed file gets a new address, so no browser
    keeps showing the old one from its cache."""
    import hashlib
    return hashlib.sha256((OUT / "assets" / name).read_bytes()).hexdigest()[:8]


def webp_copies() -> None:
    """A WebP copy of each screenshot, about a quarter of the PNG's weight, for the page."""
    for n, _ in SCREENS:
        png = OUT / "assets" / "screens" / f"{n}.png"
        webp = png.with_suffix(".webp")
        if not png.exists() or (webp.exists() and webp.stat().st_mtime >= png.stat().st_mtime):
            continue
        try:
            from PIL import Image
        except ImportError:
            raise SystemExit(f"{webp.name} is missing or older than {png.name}: install Pillow (pip install pillow)")
        Image.open(png).save(webp, "WEBP", quality=88, method=6)


def main() -> None:
    webp_copies()
    for lang, t in T.items():
        prefix = "" if lang == "en" else "fr/"
        write(f"{prefix}index.html", home(t))
        write(f"{prefix}faq/index.html", faq(t))
        write(f"{prefix}privacy/index.html", privacy(t))
    write("download/index.html", download_page())
    write("404.html", not_found())
    write("llms.txt", llms())
    write("sitemap.xml", sitemap())
    # Read by search engines only at a domain's root: it counts once the site has its own domain
    # (on github.io, the sitemap is given to Search Console instead).
    write("robots.txt", f"User-agent: *\nAllow: /\n\nSitemap: {BASE}/sitemap.xml\n")
    print(f"site written to {OUT}")


if __name__ == "__main__":
    main()
