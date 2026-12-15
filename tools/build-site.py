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
SPONSORS = "https://github.com/sponsors/kota-zo"
LEGAL = "https://mosaik.mosaik-app.workers.dev/legal"
PRIVACY = "https://mosaik.mosaik-app.workers.dev/privacy"
TERMS = "https://mosaik.mosaik-app.workers.dev/terms"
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
        "title": "Mosaik: WhatsApp, Instagram, Snapchat and more in one app, on Android, Windows and Linux",
        "description": (
            "Mosaik puts WhatsApp, Instagram, Messenger, Snapchat, Telegram, Discord, Signal and TikTok "
            "messages in one app, on Android, Windows and Linux. It connects from your device: no server reads your messages."
        ),
        "tagline": "All your messages. One app.",
        "lead": (
            "WhatsApp, Instagram, Messenger, Snapchat, Telegram, Discord, Signal and TikTok in one inbox, "
            "with all your accounts. Calls, Snaps and stories included. Your messages go straight from "
            "your phone to each network."
        ),
        "download": "Download for Android",
        "download_note": "Free · Android 10 or newer, 64-bit",
        "loading": "Looking for the latest version…",
        "version": "Version {v} · {size} MB",
        "source": "Source code",
        "nav_faq": "FAQ",
        "on_page": "On this page",
        "nav_privacy": "Privacy",
        "nav_lang": "Français",
        "screens_title": "A look inside",
        "video_title": "Mosaik in a few seconds",
        "eyebrow": "Public source code · No messaging server",
        "head_a": "All your messages.",
        "head_b": "One app.",
        "secondary": "How it works",
        "get": "Download",
        "others": "Other platforms",
        "dl_windows": "Download for Windows",
        "dl_linux": "Download for Linux",
        "soon_ios": "Coming soon to iPhone",
        "soon_mac": "Coming soon to Mac",
        "note_windows": "Free · Windows 10 or newer · Preview",
        "note_linux": "Free · AppImage · Preview (.deb and .rpm under Other platforms)",
        "note_apple": "Meanwhile, Mosaik is on Android, Windows and Linux",
        "android_req": "Android 10 or newer",
        "all_versions": "All versions on GitHub",
        "soon_short": "Soon",
        "win_req": "Windows 10 or newer",
        "linux_req": "AppImage, .deb, .rpm",
        "desk_title": "On your computer too.",
        "desk_sub": "Mosaik for Windows and Linux: the same inbox and your calls, on a big screen.",
        "desk_win": "Download for Windows",
        "desk_linux": "Download for Linux",
        "desk_note": "Windows 10 or newer · Linux: AppImage, .deb or .rpm · Preview",
        "desk_more": "Other formats",
        "desk_soon": "Available very soon.",
        "desk_apple": "iPhone and Mac: coming soon.",
        "story_title": "Everything your apps do.",
        "story_sub": "In one place, for every network.",
        "story": [
            ("One inbox", "Every chat from every network in one list. Filter by network, sort into folders, and search all your messages at once.", "inbox"),
            ("More than messages", "Voice and video calls, voice messages, Snaps, stories and reels. What each network does, without leaving Mosaik.", "chat"),
            ("Multi-account", "Personal and work side by side on all your networks. Everything in one list, or one account at a time.", "accounts"),
            ("Ghost mode", "Read without sending \"Seen\" and type without showing \"typing…\". With Premium, watch stories and open Snaps unseen.", "ghost-mode"),
        ],
        "statement_a": "Your messages stay yours.",
        "statement_b": "Mosaik has no messaging server. Everything goes straight from your phone to each network.",
        "facts": [
            ("Stored on your phone", "Your messages are kept only on your phone, encrypted."),
            ("Hidden chats", "With Extra Privacy, move chats into a private space that nothing in the app shows. It opens with your own gesture and your phone's lock."),
            ("No ads", "No ads and no third-party trackers. Only anonymous usage counts, which you can turn off."),
            ("Public source code", "Anyone can read Mosaik's code on GitHub and build the app themselves."),
        ],
        "networks_line": "Works with",
        "final_a": "Try Mosaik.",
        "final_b": "Free, and set up in a minute.",
        "networks_title": "Works with",
        "plans_title": "Free, with optional plans",
        "plans": [
            ("Free", "Every network, chats, calls and search, one account per network, no ads."),
            ("Plus", "$5.99 a month or $49 a year (€5.99 / €49 in the euro area, CHF 5.90 / CHF 49 in Switzerland): up to 3 accounts per network, scheduled messages, reminders, read without being seen."),
            ("Premium", "$9.99 a month or $89 a year (€9.99 / €89, CHF 9.90 / CHF 89): unlimited accounts, full ghost mode, saving media, voice messages to text, statistics."),
            ("Extra Privacy", "$12.99 a month or $119 a year (€12.99 / €119, CHF 12.90 / CHF 119): everything in Premium, hidden and locked chats, links and photos cleaned of trackers, no usage counts."),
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
        "faq_description": "Answers about Mosaik, the app for Android, Windows and Linux that brings together WhatsApp, Instagram, Snapchat, Telegram, Discord, Signal, Messenger and TikTok: price, privacy, installation, accounts.",
        "faq": [
            ("What is Mosaik?",
             "Mosaik is an app for Android, Windows and Linux that brings WhatsApp, Instagram, Messenger, Snapchat, Telegram, Discord, Signal and TikTok into one inbox. You chat, call, send Snaps and watch stories on all your accounts without switching apps, with a ghost mode to read unseen."),
            ("Which messaging apps does Mosaik support?",
             "WhatsApp, Instagram, Messenger, Snapchat, Telegram, Discord, Signal and TikTok. You can connect one or all of them."),
            ("Is Mosaik free?",
             "Yes. The free version has every network, one account per network and no ads. Optional plans add features: Plus ($5.99 a month or $49 a year), Premium ($9.99 a month or $89 a year) and Extra Privacy ($12.99 a month or $119 a year). Prices are in euros in the euro area and in Swiss francs in Switzerland."),
            ("Can Mosaik read my messages?",
             "No. Mosaik connects to each network straight from your phone, like the network's own app. It has no messaging server: your messages never reach Mosaik, they are stored only on your phone."),
            ("Can I use several accounts of the same network?",
             "Yes, with a plan: up to 3 accounts per network with Plus, and as many as you like with Premium and Extra Privacy. The free version has one account per network."),
            ("Can I read messages without the sender knowing?",
             "Yes. With Plus, ghost mode hides read receipts and \"typing…\" on WhatsApp, Instagram, Snapchat, Telegram and Discord. With Premium, you also stay offline, watch stories unseen and open Snaps and view-once media without the sender being told."),
            ("Can I make calls with Mosaik?",
             "Yes: voice and video calls on WhatsApp, and voice calls on Instagram, Messenger, Telegram and Discord, free."),
            ("Can I hide private chats?",
             "Yes, with Extra Privacy. Lock chats one by one, or move them into a private space: nothing in the app shows it exists, and it opens only with a gesture you choose and your phone's lock (fingerprint, face or code)."),
            ("Can I schedule messages?",
             "Yes, with Plus: scheduled messages, reminders, quick replies, and follow-ups that show who is waiting for your answer."),
            ("Can I use WhatsApp, Instagram and Snapchat in the same app?",
             "Yes. Your WhatsApp, Instagram and Snapchat chats, and those of every other network you connect, are in the same list, and you answer them from there."),
            ("Where are my messages stored?",
             "In Mosaik's private storage on your phone, encrypted. Mosaik's only server is the licence server for paid plans; it never receives messages."),
            ("Is Mosaik safe to use?",
             "Your messages go only between your phone and each network, and anyone can check Mosaik's code on GitHub. One thing to know: networks don't support third-party apps, and in rare cases one may limit an account that uses Mosaik. Try it with a secondary account first if yours matters a lot."),
            ("Can my account be banned for using Mosaik?",
             "It is rare, but possible: networks don't support unofficial apps. Mosaik connects like each network's web or desktop version to keep the risk low. Use a secondary account if yours matters a lot."),
            ("How do I install Mosaik?",
             "Download the APK from this page, open it on your phone and allow the install when Android asks. Then sign in to your networks. Mosaik needs Android 10 or newer on a 64-bit phone."),
            ("Is Mosaik on Google Play?",
             "Not yet. Mosaik is installed from this page, and the app offers its new versions itself (Settings, About Mosaik)."),
            ("How do I know the APK is genuine?",
             "Download it only from this page or from github.com/kota-zo/Mosaik. Android itself refuses an update signed by anyone else, and each release lists the APK's SHA-256 for those who want to check."),
            ("Is Mosaik open source?",
             "Not in the strict sense: its source code is public on GitHub, under the PolyForm Shield License 1.0.0, which is source-available rather than open source. You may read it, build it, change it and reuse it for any purpose, except to make a product that competes with Mosaik."),
            ("Can I get Premium for free?",
             "Yes, by inviting friends: every friend who starts using Mosaik with your invitation gives you days of Premium, and them too. Settings, Invite friends."),
            ("Is there a Mosaik for computers or iPhone?",
             "Yes for computers: Mosaik runs on Windows 10 or newer and on Linux (AppImage, .deb or .rpm), with the same engine as on the phone. The computer version is a preview: some of the phone's features are still to come. iPhone and Mac versions are coming soon."),
            ("Is Mosaik like Beeper?",
             "Both bring several messaging networks into one app. Mosaik needs no Mosaik account and no server in between: it runs on your phone, connects to each network itself and keeps your messages there."),
            ("Which languages is Mosaik in?",
             "English, French, German, Spanish, Italian and Portuguese."),
            ("How can I support Mosaik?",
             "By taking Plus or Premium, by sponsoring it on GitHub (github.com/sponsors/kota-zo), or simply by telling people about it."),
            ("Is Mosaik made by Meta, WhatsApp or Snapchat?",
             "No. Mosaik is an independent app, not affiliated with or endorsed by Meta, WhatsApp, Instagram, Messenger, Snap, Telegram, Discord, Signal or TikTok."),
            ("Where can I get help or suggest an idea?",
             "In the app: Settings, Report a problem or Suggest an idea. Or on Mosaik's Discord server."),
        ],
        "privacy_title": "Mosaik and your privacy",
        "privacy_description": "How Mosaik handles your data: messages stay on your phone, no messaging server, no ads, no third-party trackers.",
        "privacy": [
            ("Your messages stay on your phone",
             "Mosaik connects to each network directly from your phone, as the network's own app or website would. Messages, contacts, photos, calls, logins and encryption keys go only between your phone and that network, and are stored only on your phone."),
            ("No messaging server",
             "Mosaik has no server that relays messages. It cannot receive, read or keep them."),
            ("What the networks receive",
             "When you connect an account, Mosaik sends that network what its own app would: your login, what you send, and read receipts and online status unless ghost mode hides them. Each network handles this under its own privacy policy."),
            ("What Mosaik receives",
             "At most once a day, for the welcome Premium and invitations: a random install code, a code computed from your phone, the number of networks connected, and the app's version and language. For paid plans: your licence key, the plan and its end date, the e-mail address Stripe gives for the payment, and a random install code. Payments are handled by Stripe; Mosaik never sees card numbers. If you choose to send a problem report or an idea, Mosaik receives what you wrote, and an answer to it waits on the server until your app shows it. A computer paired with your phone shares the phone's Premium: the server keeps a code computed from the computer's install. Prices depend on the country of the connection, which is not kept. Anonymous usage counts (how many people use which screen, never what they write) can be turned off in Settings. This web page counts its visits and downloads anonymously, with the site or ad that led to it: no cookie, no identifier."),
            ("No ads, no third-party trackers",
             "Mosaik shows no ads and contains no advertising or tracking libraries. Its only usage counts are its own and anonymous; they can be turned off in Settings, and there are none with Extra Privacy. Messages, contacts and photos are never collected."),
        ],
        "privacy_full": "The full privacy policy:",
        "privacy_link": "Privacy policy",
        "footer_terms": "Terms",
        "nav_compare": "Compare",
        "plans_compare": "Mosaik, Beeper and Chesly compared",
        "compare_title": "A Beeper and Chesly alternative: Mosaik compared",
        "compare_description": "Looking for an alternative to Beeper or Chesly? They also put your chats in one inbox. Here is how they differ from Mosaik: where your messages go, calls, the free plan and the prices.",
        "compare_cols": ["", "Mosaik", "Beeper", "Chesly"],
        "compare_rows": [
            ("Where your messages go",
             "Straight from your device to each network, for every network. No server of ours relays them.",
             "From your device for some networks, through Beeper's cloud for the others.",
             "Through Chesly's servers: messages are decrypted there, and a copy is kept while the account is connected."),
            ("Calls",
             "Free: voice and video on WhatsApp, voice on Instagram, Messenger, Telegram and Discord.",
             "Not supported: calls are made in each network's own app.",
             "WhatsApp, Telegram and Signal, announced as part of Plus."),
            ("Free plan",
             "One account on each of the 8 networks. No ads.",
             "5 accounts, one per network.",
             "5 accounts, one per app."),
            ("Several accounts per network",
             "Plus: 3 per network, $5.99 a month or $49 a year.",
             "Plus: 3 per network, 10 in all, $9.99 a month or $99.99 a year.",
             "Plus: 3 of the same app, 10 in all, $9.99 a month or $99.99 a year."),
            ("Unlimited accounts",
             "Premium: $9.99 a month or $89 a year.",
             "Plus Plus: $49.99 a month or $499.99 a year.",
             "Plus stops at 10 accounts."),
            ("Read without being seen",
             "Plus. With Premium, stories and Snaps too.",
             "Incognito mode, with Plus.",
             "Ghost mode, with Plus."),
            ("Voice messages to text",
             "Premium, done on your phone.",
             "With Plus.",
             "With Plus."),
            ("Devices",
             "Android, Windows and Linux. iPhone and Mac to come.",
             "iPhone, iPad, Android, Mac, Windows, Linux and ChromeOS.",
             "iPhone, iPad, Android, Mac and the web."),
        ],
        "compare_table": "Side by side",
        "compare_note": "As each app describes itself on 8 December 2026 (sources below). Prices in US dollars; they may have changed since.",
        "compare_why": "Why Mosaik",
        "compare_points": [
            ("Nobody in between",
             "Mosaik connects from your phone or computer to each network, as that network's own app does. No company server holds your messages, not even ours, and not even for a moment."),
            ("Calls included, for free",
             "Answer and make your WhatsApp, Instagram, Messenger, Telegram and Discord calls in Mosaik, with the free version."),
            ("More for free, less when you pay",
             "All 8 networks in the free version. Several accounts per network cost $5.99 a month instead of $9.99, and unlimited accounts $9.99 instead of $49.99."),
            ("Your own connection",
             "Each network sees your device and your internet connection, as with its own app, not a company's servers."),
        ],
        "compare_ahead": "Where they are ahead",
        "compare_ahead_text": "Beeper and Chesly are on iPhone and Mac, and connect more networks: iMessage and Slack for both, e-mail for Chesly. Mosaik's iPhone and Mac versions are still to come.",
        "compare_sources": "Sources",
        "compare_trademarks": "Beeper and Chesly are trademarks of their owners. Mosaik is not affiliated with them.",
        "back": "Back to Mosaik",
        "not_found": "This page doesn't exist.",
    },
    "fr": {
        "lang": "fr",
        "locale": "fr_FR",
        "title": "Mosaik : WhatsApp, Instagram, Snapchat et plus dans une seule app, sur Android, Windows et Linux",
        "description": (
            "Mosaik réunit vos messages WhatsApp, Instagram, Messenger, Snapchat, Telegram, Discord, Signal "
            "et TikTok dans une seule app, sur Android, Windows et Linux. Connexion depuis votre appareil : aucun serveur ne lit vos messages."
        ),
        "tagline": "Tous vos messages. Une seule app.",
        "lead": (
            "WhatsApp, Instagram, Messenger, Snapchat, Telegram, Discord, Signal et TikTok dans une seule "
            "boîte de réception, avec tous vos comptes. Appels, Snaps et stories compris. Vos messages vont "
            "directement de votre téléphone à chaque réseau."
        ),
        "download": "Télécharger pour Android",
        "download_note": "Gratuit · Android 10 ou plus récent, 64 bits",
        "loading": "Recherche de la dernière version…",
        "version": "Version {v} · {size} Mo",
        "source": "Code source",
        "nav_faq": "Questions",
        "on_page": "Sur cette page",
        "nav_privacy": "Confidentialité",
        "nav_lang": "English",
        "screens_title": "Aperçu",
        "video_title": "Mosaik en quelques secondes",
        "eyebrow": "Code source public · Aucun serveur de messagerie",
        "head_a": "Tous vos messages.",
        "head_b": "Une seule app.",
        "secondary": "Comment ça marche",
        "get": "Télécharger",
        "others": "Autres plateformes",
        "dl_windows": "Télécharger pour Windows",
        "dl_linux": "Télécharger pour Linux",
        "soon_ios": "Bientôt sur iPhone",
        "soon_mac": "Bientôt sur Mac",
        "note_windows": "Gratuit · Windows 10 ou plus récent · Aperçu",
        "note_linux": "Gratuit · AppImage · Aperçu (.deb et .rpm dans Autres plateformes)",
        "note_apple": "En attendant, Mosaik est sur Android, Windows et Linux",
        "android_req": "Android 10 ou plus récent",
        "all_versions": "Toutes les versions sur GitHub",
        "soon_short": "Bientôt",
        "win_req": "Windows 10 ou plus récent",
        "linux_req": "AppImage, .deb, .rpm",
        "desk_title": "Aussi sur votre ordinateur.",
        "desk_sub": "Mosaik pour Windows et Linux : la même boîte de réception et vos appels, sur grand écran.",
        "desk_win": "Télécharger pour Windows",
        "desk_linux": "Télécharger pour Linux",
        "desk_note": "Windows 10 ou plus récent · Linux : AppImage, .deb ou .rpm · Aperçu",
        "desk_more": "Autres formats",
        "desk_soon": "Disponible très bientôt.",
        "desk_apple": "iPhone et Mac : bientôt.",
        "story_title": "Tout ce que font vos apps.",
        "story_sub": "Au même endroit, pour chaque réseau.",
        "story": [
            ("Une seule boîte", "Toutes les discussions de tous les réseaux dans une liste. Filtrez par réseau, rangez en dossiers, et cherchez dans tous vos messages à la fois.", "inbox"),
            ("Bien plus que des messages", "Appels audio et vidéo, messages vocaux, Snaps, stories et reels. Ce que fait chaque réseau, sans quitter Mosaik.", "chat"),
            ("Multi-compte", "Perso et travail côte à côte sur tous vos réseaux. Tout dans une liste, ou un compte à la fois.", "accounts"),
            ("Mode fantôme", "Lisez sans envoyer « Vu » et écrivez sans afficher « en train d'écrire ». Avec Premium, regardez les stories et ouvrez les Snaps sans être vu.", "ghost-mode"),
        ],
        "statement_a": "Vos messages restent à vous.",
        "statement_b": "Mosaik n'a aucun serveur de messagerie. Tout va directement de votre téléphone à chaque réseau.",
        "facts": [
            ("Gardés sur votre téléphone", "Vos messages ne sont enregistrés que sur votre téléphone, chiffrés."),
            ("Discussions cachées", "Avec Extra Privacy, mettez des discussions dans un espace privé que rien ne montre dans l'app. Il s'ouvre avec votre propre geste et le verrou de votre téléphone."),
            ("Sans publicité", "Aucune publicité, aucun traceur tiers. Seulement des statistiques d'usage anonymes, que vous pouvez couper."),
            ("Code source public", "Tout le monde peut lire le code de Mosaik sur GitHub et compiler l'app soi-même."),
        ],
        "networks_line": "Fonctionne avec",
        "final_a": "Essayez Mosaik.",
        "final_b": "Gratuit, et prêt en une minute.",
        "networks_title": "Fonctionne avec",
        "plans_title": "Gratuit, avec des offres en option",
        "plans": [
            ("Gratuit", "Tous les réseaux, discussions, appels et recherche, un compte par réseau, sans publicité."),
            ("Plus", "5,99 € par mois ou 49 € par an (5,90 CHF ou 49 CHF en Suisse, 5,99 $ ou 49 $ ailleurs) : jusqu'à 3 comptes par réseau, messages programmés, rappels, lire sans être vu."),
            ("Premium", "9,99 € par mois ou 89 € par an (9,90 CHF ou 89 CHF en Suisse) : comptes illimités, mode fantôme complet, enregistrement des médias, messages vocaux en texte, statistiques."),
            ("Extra Privacy", "12,99 € par mois ou 119 € par an (12,90 CHF ou 119 CHF en Suisse) : tout Premium, discussions cachées et verrouillées, liens et photos nettoyés des traceurs, aucune statistique d'usage."),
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
        "faq_description": "Réponses sur Mosaik, l'app pour Android, Windows et Linux qui réunit WhatsApp, Instagram, Snapchat, Telegram, Discord, Signal, Messenger et TikTok : prix, confidentialité, installation, comptes.",
        "faq": [
            ("Qu'est-ce que Mosaik ?",
             "Mosaik est une app pour Android, Windows et Linux qui réunit WhatsApp, Instagram, Messenger, Snapchat, Telegram, Discord, Signal et TikTok dans une seule boîte de réception. Vous discutez, appelez, envoyez des Snaps et regardez les stories sur tous vos comptes sans changer d'app, avec un mode fantôme pour lire sans être vu."),
            ("Quelles messageries Mosaik prend-il en charge ?",
             "WhatsApp, Instagram, Messenger, Snapchat, Telegram, Discord, Signal et TikTok. Vous pouvez en connecter un seul ou tous."),
            ("Mosaik est-il gratuit ?",
             "Oui. La version gratuite a tous les réseaux, un compte par réseau et aucune publicité. Des offres en option ajoutent des fonctions : Plus (5,99 € par mois ou 49 € par an), Premium (9,99 € par mois ou 89 € par an) et Extra Privacy (12,99 € par mois ou 119 € par an). Les prix sont en francs suisses en Suisse et en dollars hors d’Europe."),
            ("Mosaik peut-il lire mes messages ?",
             "Non. Mosaik se connecte à chaque réseau directement depuis votre téléphone, comme l'app du réseau. Il n'a pas de serveur de messagerie : vos messages n'arrivent jamais chez Mosaik, ils ne sont enregistrés que sur votre téléphone."),
            ("Peut-on avoir plusieurs comptes du même réseau ?",
             "Oui, avec une offre : jusqu'à 3 comptes par réseau avec Plus, autant que vous voulez avec Premium et Extra Privacy. La version gratuite a un compte par réseau."),
            ("Peut-on lire les messages sans que l'autre le sache ?",
             "Oui. Avec Plus, le mode fantôme masque les accusés de lecture et « en train d'écrire » sur WhatsApp, Instagram, Snapchat, Telegram et Discord. Avec Premium, vous restez aussi hors ligne, regardez les stories sans être vu et ouvrez les Snaps et les médias à vue unique sans que l'expéditeur soit prévenu."),
            ("Peut-on appeler avec Mosaik ?",
             "Oui : appels audio et vidéo sur WhatsApp, et appels audio sur Instagram, Messenger, Telegram et Discord, gratuitement."),
            ("Peut-on cacher des discussions privées ?",
             "Oui, avec Extra Privacy. Verrouillez des discussions une par une, ou mettez-les dans un espace privé : rien dans l'app ne montre qu'il existe, et il ne s'ouvre qu'avec un geste que vous choisissez et le verrou de votre téléphone (empreinte, visage ou code)."),
            ("Peut-on programmer des messages ?",
             "Oui, avec Plus : messages programmés, rappels, réponses rapides, et relances qui montrent qui attend votre réponse."),
            ("Peut-on utiliser WhatsApp, Instagram et Snapchat dans la même app ?",
             "Oui. Vos discussions WhatsApp, Instagram et Snapchat, et celles de tous les autres réseaux connectés, sont dans la même liste, et vous y répondez depuis là."),
            ("Où sont enregistrés mes messages ?",
             "Dans l'espace privé de Mosaik sur votre téléphone, chiffrés. Le seul serveur de Mosaik est celui des licences pour les offres payantes ; il ne reçoit jamais de messages."),
            ("Mosaik est-il sûr ?",
             "Vos messages passent seulement entre votre téléphone et chaque réseau, et tout le monde peut vérifier le code de Mosaik sur GitHub. À savoir : les réseaux n'acceptent pas les apps tierces, et dans de rares cas l'un d'eux peut limiter un compte qui utilise Mosaik. Essayez d'abord avec un compte secondaire si le vôtre est important."),
            ("Mon compte peut-il être banni si j'utilise Mosaik ?",
             "C'est rare, mais possible : les réseaux n'acceptent pas les apps non officielles. Mosaik se connecte comme la version web ou ordinateur de chaque réseau pour garder ce risque faible. Utilisez un compte secondaire si le vôtre est important."),
            ("Comment installer Mosaik ?",
             "Téléchargez l'APK depuis cette page, ouvrez-le sur votre téléphone et autorisez l'installation quand Android le demande. Connectez-vous ensuite à vos réseaux. Mosaik demande Android 10 ou plus récent sur un téléphone 64 bits."),
            ("Mosaik est-il sur Google Play ?",
             "Pas encore. Mosaik s'installe depuis cette page, et l'app propose elle-même ses nouvelles versions (Réglages, À propos de Mosaik)."),
            ("Comment savoir si l'APK est authentique ?",
             "Téléchargez-le seulement depuis cette page ou depuis github.com/kota-zo/Mosaik. Android refuse de lui-même une mise à jour signée par quelqu'un d'autre, et chaque release donne le SHA-256 de l'APK pour qui veut vérifier."),
            ("Mosaik est-il open source ?",
             "Pas au sens strict : son code source est public sur GitHub, sous licence PolyForm Shield 1.0.0, une licence « source disponible » plutôt qu'open source. Vous pouvez le lire, le compiler, le modifier et le réutiliser pour tout usage, sauf pour faire un produit concurrent de Mosaik."),
            ("Peut-on avoir Premium gratuitement ?",
             "Oui, en invitant des amis : chaque ami qui commence à utiliser Mosaik avec votre invitation vous donne des jours de Premium, à lui aussi. Réglages, Inviter des amis."),
            ("Y a-t-il Mosaik pour ordinateur ou iPhone ?",
             "Oui pour les ordinateurs : Mosaik fonctionne sur Windows 10 ou plus récent et sur Linux (AppImage, .deb ou .rpm), avec le même moteur que sur le téléphone. La version ordinateur est un aperçu : certaines fonctions du téléphone arrivent encore. Les versions iPhone et Mac arrivent bientôt."),
            ("Mosaik est-il comme Beeper ?",
             "Les deux réunissent plusieurs messageries dans une app. Mosaik ne demande ni compte Mosaik ni serveur au milieu : il tourne sur votre téléphone, se connecte lui-même à chaque réseau et y garde vos messages."),
            ("En quelles langues est Mosaik ?",
             "Français, anglais, allemand, espagnol, italien et portugais."),
            ("Comment soutenir Mosaik ?",
             "En prenant Plus ou Premium, en le soutenant sur GitHub Sponsors (github.com/sponsors/kota-zo), ou simplement en en parlant autour de vous."),
            ("Mosaik est-il fait par Meta, WhatsApp ou Snapchat ?",
             "Non. Mosaik est une app indépendante, ni affiliée à Meta, WhatsApp, Instagram, Messenger, Snap, Telegram, Discord, Signal ou TikTok, ni approuvée par eux."),
            ("Où trouver de l'aide ou proposer une idée ?",
             "Dans l'app : Réglages, Signaler un problème ou Proposer une idée. Ou sur le serveur Discord de Mosaik."),
        ],
        "privacy_title": "Mosaik et votre vie privée",
        "privacy_description": "Comment Mosaik traite vos données : messages sur votre téléphone, pas de serveur de messagerie, pas de publicité, pas de traceur tiers.",
        "privacy": [
            ("Vos messages restent sur votre téléphone",
             "Mosaik se connecte à chaque réseau directement depuis votre téléphone, comme l'app ou le site du réseau. Messages, contacts, photos, appels, identifiants et clés de chiffrement passent seulement entre votre téléphone et ce réseau, et ne sont enregistrés que sur votre téléphone."),
            ("Pas de serveur de messagerie",
             "Mosaik n'a aucun serveur qui relaie les messages. Il ne peut ni les recevoir, ni les lire, ni les garder."),
            ("Ce que reçoivent les réseaux",
             "Quand vous connectez un compte, Mosaik envoie à ce réseau ce que son app enverrait : vos identifiants, ce que vous envoyez, et les accusés de lecture et le statut en ligne sauf si le mode fantôme les masque. Chaque réseau les traite selon sa propre politique."),
            ("Ce que reçoit Mosaik",
             "Au plus une fois par jour, pour le Premium d'accueil et les invitations : un code d'installation tiré au hasard, un code calculé à partir de votre téléphone, le nombre de réseaux connectés, la version et la langue de l'app. Pour les offres payantes : votre clé de licence, l'offre et sa date de fin, l'adresse e-mail donnée par Stripe pour le paiement, et un code d'installation tiré au hasard. Les paiements passent par Stripe ; Mosaik ne voit jamais les numéros de carte. Si vous choisissez d'envoyer un signalement ou une idée, Mosaik reçoit ce que vous avez écrit, et une réponse attend sur le serveur que votre app l'affiche. Un ordinateur relié à votre téléphone partage le Premium du téléphone : le serveur garde un code calculé à partir de l'installation de l'ordinateur. Les prix dépendent du pays de la connexion, qui n'est pas conservé. Les statistiques d'usage anonymes (combien de personnes utilisent quel écran, jamais ce qu'elles écrivent) se désactivent dans les réglages. Cette page web compte ses visites et téléchargements de façon anonyme, avec le site ou la publicité qui y a mené : aucun cookie, aucun identifiant."),
            ("Pas de publicité, pas de traceur tiers",
             "Mosaik n'affiche aucune publicité et ne contient aucune bibliothèque de publicité ou de suivi. Ses seules statistiques d'usage sont les siennes et anonymes ; elles se coupent dans les réglages, et il n'y en a aucune avec Extra Privacy. Les messages, contacts et photos ne sont jamais collectés."),
        ],
        "privacy_full": "La politique de confidentialité complète :",
        "privacy_link": "Politique de confidentialité",
        "footer_terms": "Conditions",
        "nav_compare": "Comparer",
        "plans_compare": "Mosaik, Beeper et Chesly comparés",
        "compare_title": "Une alternative à Beeper et Chesly : Mosaik comparé",
        "compare_description": "Vous cherchez une alternative à Beeper ou à Chesly ? Eux aussi réunissent vos discussions dans une seule boîte. Voici ce qui les distingue de Mosaik : où passent vos messages, les appels, la version gratuite et les prix.",
        "compare_cols": ["", "Mosaik", "Beeper", "Chesly"],
        "compare_rows": [
            ("Où passent vos messages",
             "Directement de votre appareil à chaque réseau, pour tous les réseaux. Aucun serveur à nous ne les relaie.",
             "Depuis votre appareil pour certains réseaux, par le cloud de Beeper pour les autres.",
             "Par les serveurs de Chesly : les messages y sont déchiffrés, et une copie y est gardée tant que le compte est connecté."),
            ("Appels",
             "Gratuits : voix et vidéo sur WhatsApp, voix sur Instagram, Messenger, Telegram et Discord.",
             "Non pris en charge : les appels se font dans l'app de chaque réseau.",
             "WhatsApp, Telegram et Signal, annoncés avec Plus."),
            ("Version gratuite",
             "Un compte sur chacun des 8 réseaux. Sans publicité.",
             "5 comptes, un par réseau.",
             "5 comptes, un par app."),
            ("Plusieurs comptes par réseau",
             "Plus : 3 par réseau, 5,99 $ par mois ou 49 $ par an.",
             "Plus : 3 par réseau, 10 en tout, 9,99 $ par mois ou 99,99 $ par an.",
             "Plus : 3 de la même app, 10 en tout, 9,99 $ par mois ou 99,99 $ par an."),
            ("Comptes illimités",
             "Premium : 9,99 $ par mois ou 89 $ par an.",
             "Plus Plus : 49,99 $ par mois ou 499,99 $ par an.",
             "Plus s'arrête à 10 comptes."),
            ("Lire sans être vu",
             "Plus. Avec Premium, les stories et les Snaps aussi.",
             "Mode incognito, avec Plus.",
             "Mode fantôme, avec Plus."),
            ("Messages vocaux en texte",
             "Premium, fait sur votre téléphone.",
             "Avec Plus.",
             "Avec Plus."),
            ("Appareils",
             "Android, Windows et Linux. iPhone et Mac à venir.",
             "iPhone, iPad, Android, Mac, Windows, Linux et ChromeOS.",
             "iPhone, iPad, Android, Mac et le web."),
        ],
        "compare_table": "Côte à côte",
        "compare_note": "Selon ce que chaque app dit d'elle-même le 8 décembre 2026 (sources plus bas). Prix en dollars américains ; ils ont pu changer depuis.",
        "compare_why": "Pourquoi Mosaik",
        "compare_points": [
            ("Personne entre vous et vos réseaux",
             "Mosaik se connecte depuis votre téléphone ou votre ordinateur à chaque réseau, comme l'app de ce réseau. Aucun serveur d'entreprise ne garde vos messages, pas même le nôtre, pas même un instant."),
            ("Les appels inclus, gratuitement",
             "Passez et recevez vos appels WhatsApp, Instagram, Messenger, Telegram et Discord dans Mosaik, avec la version gratuite."),
            ("Plus de gratuit, moins cher quand on paie",
             "Les 8 réseaux dans la version gratuite. Plusieurs comptes par réseau coûtent 5,99 $ par mois au lieu de 9,99 $, et les comptes illimités 9,99 $ au lieu de 49,99 $."),
            ("Votre propre connexion",
             "Chaque réseau voit votre appareil et votre connexion internet, comme avec sa propre app, pas les serveurs d'une entreprise."),
        ],
        "compare_ahead": "Là où ils sont devant",
        "compare_ahead_text": "Beeper et Chesly sont sur iPhone et Mac, et connectent plus de réseaux : iMessage et Slack pour les deux, l'e-mail pour Chesly. Les versions iPhone et Mac de Mosaik sont encore à venir.",
        "compare_sources": "Sources",
        "compare_trademarks": "Beeper et Chesly sont des marques de leurs propriétaires. Mosaik n'est pas affilié à eux.",
        "back": "Retour à Mosaik",
        "not_found": "Cette page n'existe pas.",
    },
}

PAGES = {"home": "", "faq": "faq/", "privacy": "privacy/", "compare": "compare/"}

# Where the comparison's facts come from (checked on 8 December 2026).
COMPARE_SOURCES = [
    ("Beeper: FAQ", "https://beeper.com/faq"),
    ("Beeper: Plus and Plus Plus", "https://help.beeper.com/en_US/beeper-plus/beeper-plus-and-beeper-plus-plus-faqs"),
    ("Beeper: calls", "https://help.beeper.com/how-to-manage-native-app-notification-for-chat-networks-that-supports-calls"),
    ("Chesly vs Beeper (Chesly)", "https://chesly.app/beeper-alternative"),
    ("Chesly Plus", "https://chesly.app/plus"),
    ("Chesly on the App Store", "https://apps.apple.com/us/app/chesly-all-in-one-messenger/id6760231731"),
]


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
</nav>
<div class="end">
<a class="gh" href="{REPO}" aria-label="GitHub">{GITHUB}<span>GitHub</span></a>
<a class="get" href="{r}download/">{ARROW}<span>{e(t['get'])}</span></a>
<a class="lang" href="{url(other, page)}" hreflang="{other}" lang="{other}" aria-label="{e(t['nav_lang'])}"><span class="long">{e(t['nav_lang'])}</span><span class="short">{other.upper()}</span></a>
</div>
</header>
"""


# Simple Icons paths (CC0): Windows and Tux.
WINDOWS = '<svg viewBox="0 0 24 24" width="17" height="17" aria-hidden="true"><path fill="currentColor" d="M0 3.4 9.8 2v9.5H0zm10.9-1.6L24 0v11.4H10.9zM0 12.6h9.8V22L0 20.6zm10.9 0H24V24l-13.1-1.8z"/></svg>'
LINUX = '<svg viewBox="0 0 24 24" width="17" height="17" aria-hidden="true"><path fill="currentColor" d="M12.5 2c-1.9 0-3.2 1.6-3.2 4 0 1.1.2 2 .1 2.8-.2 1.1-1.3 2.2-2.2 3.8-.9 1.6-1.6 3.4-1.4 4.7-.5.3-1 .9-1.3 1.3-.4.5-.2 1 .3 1.3.6.4 1.1.7 1.5 1.2.6.6 1.6 1.1 2.6.8.5-.2.9-.5 1.1-.9 1 .2 2.6.2 3.9 0 .2.4.6.7 1.1.9 1 .3 2-.2 2.6-.8.4-.5.9-.8 1.5-1.2.5-.3.7-.8.3-1.3-.3-.4-.8-1-1.3-1.3.2-1.3-.5-3.1-1.4-4.7-.9-1.6-2-2.7-2.2-3.8-.1-.8.1-1.7.1-2.8 0-2.4-1.3-4-3.1-4zm-1.2 3.4c.4 0 .7.5.7 1.1 0 .3-.1.6-.2.8l-.5-.1c.1-.2.1-.4.1-.6 0-.4-.1-.6-.2-.6s-.3.2-.3.6v.3l-.4.2c-.1-.2-.1-.4-.1-.6 0-.6.4-1.1.9-1.1zm2.6 0c.5 0 .9.5.9 1.1 0 .3 0 .5-.1.7l-.5-.2c.1-.1.1-.3.1-.5 0-.4-.2-.6-.4-.6s-.3.3-.3.6v.2l-.5-.1V6.5c0-.6.4-1.1.8-1.1zm-1.4 2.3c.6 0 1.4.4 1.9.6.3.1.3.4.1.5-.6.3-1.3.8-2 .8s-1.3-.5-1.8-.8c-.2-.1-.2-.4 0-.5.5-.3 1.2-.6 1.8-.6z"/></svg>'
GITHUB = '<svg viewBox="0 0 24 24" width="17" height="17" aria-hidden="true"><path fill="currentColor" d="M12 .3a12 12 0 0 0-3.8 23.4c.6.1.8-.3.8-.6v-2c-3.3.7-4-1.6-4-1.6-.6-1.4-1.4-1.8-1.4-1.8-1-.7.1-.7.1-.7 1.2.1 1.8 1.2 1.8 1.2 1 1.8 2.8 1.3 3.5 1 0-.8.4-1.3.7-1.6-2.7-.3-5.5-1.3-5.5-5.9 0-1.3.5-2.4 1.2-3.2-.1-.3-.5-1.5.1-3.2 0 0 1-.3 3.3 1.2a11.5 11.5 0 0 1 6 0C17.3 4.7 18.3 5 18.3 5c.7 1.7.2 2.9.1 3.2.8.8 1.2 1.9 1.2 3.2 0 4.6-2.8 5.6-5.5 5.9.4.4.8 1.1.8 2.2v3.3c0 .3.2.7.8.6A12 12 0 0 0 12 .3"/></svg>'
ANDROID = '<svg viewBox="0 0 24 24" width="17" height="17" aria-hidden="true"><path fill="currentColor" d="m17.6 9.5 1.8-3.2a.4.4 0 0 0-.6-.4l-1.9 3.2a11.4 11.4 0 0 0-9.8 0L5.2 5.9a.4.4 0 1 0-.6.4l1.8 3.2A10.8 10.8 0 0 0 1 18h22a10.8 10.8 0 0 0-5.4-8.5zM7 15.3a1.3 1.3 0 1 1 0-2.6 1.3 1.3 0 0 1 0 2.6zm10 0a1.3 1.3 0 1 1 0-2.6 1.3 1.3 0 0 1 0 2.6z"/></svg>'
CHEVRON = '<svg viewBox="0 0 24 24" width="16" height="16" aria-hidden="true"><path fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" d="m6 9 6 6 6-6"/></svg>'
ARROW = '<svg viewBox="0 0 24 24" width="18" height="18" aria-hidden="true"><path fill="currentColor" d="M12 3a1 1 0 0 1 1 1v9.6l3.3-3.3a1 1 0 1 1 1.4 1.4l-5 5a1 1 0 0 1-1.4 0l-5-5a1 1 0 1 1 1.4-1.4l3.3 3.3V4a1 1 0 0 1 1-1zM5 19h14a1 1 0 1 1 0 2H5a1 1 0 1 1 0-2z"/></svg>'


def download_button(t: dict, secondary: str = "") -> str:
    second = f'<a class="ghost" href="{secondary}">{e(t["secondary"])}</a>' if secondary else ""
    # The button and its note change to the visitor's system (download.js): Windows and Linux
    # once their app is published, "coming soon" on an iPhone or a Mac.
    per_os = " ".join(f'data-{k.replace("_", "-")}="{e(t[k])}"' for k in
                      ("dl_windows", "dl_linux", "soon_ios", "soon_mac", "note_windows", "note_linux", "note_apple"))
    return f"""<div class="download" data-version="{e(t['version'])}" data-loading="{e(t['loading'])}" {per_os}>
<div class="buttons"><a class="button" href="{REPO}/releases" data-apk>{ARROW}<span data-main>{e(t['download'])}</span></a>{second}</div>
<p class="note" data-note>{e(t['download_note'])}</p>
<p class="note version" data-label></p>
{platforms(t)}
</div>
"""


def platforms(t: dict) -> str:
    """The other systems, one button under the Android one that opens a short list."""
    return f"""<details class="platforms" data-soon="{e(t['soon_short'])}" data-current="android">
<summary class="ghost">{e(t['others'])}{CHEVRON}</summary>
<ul class="menu">
<li data-os="android"><a href="{REPO}/releases">{ANDROID}<span>Android</span><small>{e(t['android_req'])}</small></a></li>
<li data-os="windows"><a href="{REPO}/releases">{WINDOWS}<span>Windows</span><small>{e(t['win_req'])}</small></a></li>
<li data-os="linux"><a href="{REPO}/releases">{LINUX}<span>Linux</span><small>{e(t['linux_req'])}</small></a></li>
<li data-os="apple"><span class="off"><span>iPhone · Mac</span><small>{e(t['soon_short'])}</small></span></li>
<li class="all"><a href="{REPO}/releases">{e(t['all_versions'])}</a></li>
</ul>
</details>"""


def home_of(t: dict, r: str) -> str:
    return r if t["lang"] == "en" else f"{r}fr/"


def footer(t: dict, depth: int) -> str:
    r = rel(depth)
    return f"""<footer class="section">
<p class="disclaimer">{e(t['disclaimer'])}</p>
<p class="links site-links"><a href="{home_of(t, r)}faq/">{e(t['nav_faq'])}</a><a href="{home_of(t, r)}privacy/">{e(t['nav_privacy'])}</a><a href="{home_of(t, r)}compare/">{e(t['nav_compare'])}</a><a href="{url('fr' if t['lang'] == 'en' else 'en', 'home')}" lang="{'fr' if t['lang'] == 'en' else 'en'}">{e(t['nav_lang'])}</a></p>
<p class="links"><a href="{REPO}">GitHub</a><a href="{DISCORD}">Discord</a><a href="{SPONSORS}">GitHub Sponsors</a><a href="{REPO}/blob/main/LICENSE">{e(t['footer_licence'])}</a><a href="{TERMS}">{e(t['footer_terms'])}</a><a href="{PRIVACY}">{e(t['privacy_link'])}</a><a href="{LEGAL}" rel="nofollow">{e(t['footer_legal'])}</a></p>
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
            {"@type": "Offer", "name": "Free", "price": "0", "priceCurrency": "USD"},
            {"@type": "Offer", "name": "Plus", "price": "5.99", "priceCurrency": "USD"},
            {"@type": "Offer", "name": "Premium", "price": "9.99", "priceCurrency": "USD"},
            {"@type": "Offer", "name": "Extra Privacy", "price": "12.99", "priceCurrency": "USD"},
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
        f'<img src="{r}assets/screens/{n}.webp" alt="{e(caption(t, n))}" width="{SCREEN_W}" height="{SCREEN_H}" decoding="async" data-screen="{n}"{" class=\"on\"" if i == 0 else ""}{"" if i == 0 else " loading=\"lazy\""}>'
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
        f'<li class="step" data-screen="{n}"><div class="mini"><img src="{rel(depth)}assets/screens/{n}.webp" alt="" width="{SCREEN_W}" height="{SCREEN_H}" loading="lazy" decoding="async"></div><span class="num">0{i + 1}</span><h3>{e(a)}</h3><p>{e(b)}</p></li>'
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
<h1 class="headline lit" data-lit="top">{words(t['head_a'], False)}<span class="keep">{words(t['head_b'], True).rstrip()}</span></h1>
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
<section class="section computer" id="computer" aria-labelledby="computer-title">
<h2 id="computer-title" class="title lit reveal">{e(t['desk_title'])} {lit(t['desk_sub'])}</h2>
<div class="desktop reveal" data-soon="{e(t['desk_soon'])}">
<div class="buttons"><a class="button" data-os="windows" href="{REPO}/releases">{WINDOWS}<span>{e(t['desk_win'])}</span></a><a class="ghost" data-os="linux" href="{REPO}/releases">{LINUX}<span>{e(t['desk_linux'])}</span></a></div>
<p class="note">{e(t['desk_note'])}</p>
<p class="note"><a class="more-formats" href="{REPO}/releases">{e(t['desk_more'])}</a></p>
<p class="note apple">{e(t['desk_apple'])}</p>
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
<p class="center reveal"><a class="more" href="{home_url}compare/">{e(t['plans_compare'])} →</a></p>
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


def compare(t: dict) -> str:
    depth = 1 if t["lang"] == "en" else 2
    sections = [t["compare_table"], t["compare_why"], t["compare_ahead"], t["compare_sources"]]
    side = "".join(f'<li><a href="#{slug(a)}">{e(a)}</a></li>' for a in sections)
    cols = "".join(f'<th scope="col"{" class=me" if c == "Mosaik" else ""}>{e(c)}</th>' for c in t["compare_cols"])
    rows = "".join(
        f'<tr><th scope="row">{e(label)}</th><td class="me" data-col="Mosaik">{e(m)}</td><td data-col="Beeper">{e(b)}</td><td data-col="Chesly">{e(c)}</td></tr>'
        for label, m, b, c in t["compare_rows"]
    )
    points = "".join(f"<li><h3>{e(a)}</h3><p>{e(b)}</p></li>" for a, b in t["compare_points"])
    sources = "".join(f'<li><a href="{s}" rel="nofollow noopener">{e(n)}</a></li>' for n, s in COMPARE_SOURCES)
    a, b, c, d = (slug(x) for x in sections)
    return (
        head(t, "compare", t["compare_title"], t["compare_description"], depth, [])
        + '<div class="page-frame">\n'
        + nav(t, "compare", depth)
        + f"""<div class="docs">
<aside class="side"><p class="kicker">{e(t['on_page'])}</p><ul>{side}</ul></aside>
<main class="doc compare">
<p class="eyebrow reveal">Mosaik</p>
<h1 class="doc-title reveal">{e(t['compare_title'])}</h1>
<p class="lead reveal">{e(t['compare_description'])}</p>
<article id="{a}" class="reveal"><h2>{e(t['compare_table'])}</h2>
<div class="table-wrap"><table><thead><tr>{cols}</tr></thead><tbody>{rows}</tbody></table></div>
<p class="note">{e(t['compare_note'])}</p></article>
<article id="{b}" class="reveal"><h2>{e(t['compare_why'])}</h2><ul class="points">{points}</ul></article>
<article id="{c}" class="reveal"><h2>{e(t['compare_ahead'])}</h2><p>{e(t['compare_ahead_text'])}</p></article>
<article id="{d}" class="reveal"><h2>{e(t['compare_sources'])}</h2><ul class="sources">{sources}</ul><p class="note">{e(t['compare_trademarks'])}</p></article>
<div class="reveal end">{download_button(t)}</div>
</main>
</div>
"""
        + footer(t, depth)
    )


def download_page() -> str:
    # Sends straight to the newest published download for the visitor's system (drafts are never
    # public): the APK, or the desktop app once it is out; "coming soon" on Apple's; the releases
    # page if GitHub can't be asked.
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
<script>mosaikFor().then(f => {{ const s = document.querySelector("[data-status]"); if (f.soon) s.textContent = "Mosaik is coming soon to iPhone and Mac. Meanwhile, it is on Android, Windows and Linux."; else if (f.url) {{ mosaikCount("download"); location.replace(f.url); }} else s.textContent = "Open the releases to download Mosaik."; }});</script>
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
        "Mosaik is an independent app for Android, Windows and Linux (not affiliated with Meta, Snap, Telegram, Discord, Signal or TikTok) "
        "that puts the chats of several messaging networks in one inbox. Messages stay on the device; Mosaik has no "
        "messaging server.",
        "",
        "- Networks: " + ", ".join(NETWORKS),
        "- Platforms: Android 10 or newer, 64-bit phones, installed from its APK (not on Google Play yet); Windows 10 or newer and Linux (AppImage, .deb, .rpm), a preview. iPhone and Mac versions are coming soon.",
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
        f"- [Compare]({url('en', 'compare')}): Mosaik, Beeper and Chesly side by side",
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


# The phone on the page has a real phone's shape (19.5 by 9, like most Android phones today);
# the screenshots are 16 by 9. They are made taller where nothing is drawn: every band of
# rows that is one plain colour across (the black between chats, under the status bar, an
# empty screen) gets a little higher, so nothing is cropped and nothing is invented.
SCREEN_W, SCREEN_H = 540, 1170


def taller(im):
    from PIL import Image
    im = im.convert("RGB")
    w, h = im.size
    plain = []
    for y in range(h):
        lo, hi = zip(*im.crop((0, y, w, y + 1)).getextrema())
        plain.append(max(b - a for a, b in zip(lo, hi)) <= 6)
    runs, y = [], 0
    while y < h:
        if plain[y]:
            start = y
            while y < h and plain[y]:
                y += 1
            if y - start >= 3:
                runs.append((start, y))
        else:
            y += 1
    extra = round(w * SCREEN_H / SCREEN_W) - h
    total = sum(b - a for a, b in runs)
    if extra <= 0 or not total:
        return im.resize((SCREEN_W, SCREEN_H))
    # In proportion to each band's height, no band more than doubled while others can grow.
    size = [b - a for a, b in runs]
    add = [0] * len(runs)
    left = extra
    while left > 0:
        open_ = [i for i in range(len(runs)) if add[i] < size[i]]
        if not open_:
            add[size.index(max(size))] += left
            break
        room = sum(size[i] for i in open_)
        given = 0
        for i in open_:
            more = min(left * size[i] // room, size[i] - add[i])
            add[i] += more
            given += more
        if not given:  # what rounding left: a pixel to the biggest band still open
            add[max(open_, key=lambda i: size[i])] += 1
            given = 1
        left -= given
    out = Image.new("RGB", (w, h + extra))
    src = dst = 0
    for (a, b), more in zip(runs, add):
        out.paste(im.crop((0, src, w, b)), (0, dst))
        dst += b - src
        if more:
            out.paste(im.crop((0, b - 1, w, b)).resize((w, more)), (0, dst))
            dst += more
        src = b
    out.paste(im.crop((0, src, w, h)), (0, dst))
    return out.resize((SCREEN_W, SCREEN_H)) if out.size != (SCREEN_W, SCREEN_H) else out


def webp_copies() -> None:
    """For the page: each screenshot at the phone's shape, in WebP (a quarter of the PNG)."""
    for n, _ in SCREENS:
        png = OUT / "assets" / "screens" / f"{n}.png"
        webp = png.with_suffix(".webp")
        if not png.exists() or (webp.exists() and webp.stat().st_mtime >= max(png.stat().st_mtime, pathlib.Path(__file__).stat().st_mtime)):
            continue
        try:
            from PIL import Image
        except ImportError:
            raise SystemExit(f"{webp.name} is missing or older than {png.name}: install Pillow (pip install pillow)")
        taller(Image.open(png)).save(webp, "WEBP", quality=88, method=6)


def main() -> None:
    webp_copies()
    for lang, t in T.items():
        prefix = "" if lang == "en" else "fr/"
        write(f"{prefix}index.html", home(t))
        write(f"{prefix}faq/index.html", faq(t))
        write(f"{prefix}privacy/index.html", privacy(t))
        write(f"{prefix}compare/index.html", compare(t))
    write("download/index.html", download_page())
    # Google Search Console's proof of ownership: to stay, or the site stops being verified.
    write("googlef7574187f9dfbb61.html", "google-site-verification: googlef7574187f9dfbb61.html")
    write("404.html", not_found())
    write("llms.txt", llms())
    write("sitemap.xml", sitemap())
    # Read by search engines only at a domain's root: it counts once the site has its own domain
    # (on github.io, the sitemap is given to Search Console instead).
    write("robots.txt", f"User-agent: *\nAllow: /\n\nSitemap: {BASE}/sitemap.xml\n")
    print(f"site written to {OUT}")


if __name__ == "__main__":
    main()
