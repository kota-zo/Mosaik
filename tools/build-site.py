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
import re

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
        "story_title": "Explore Mosaik.",
        "story_sub": "Choose a feature to preview it.",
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
            ("Plus", "Up to 3 accounts per network, scheduled messages, reminders, read without being seen."),
            ("Premium", "Unlimited accounts, full ghost mode, saving media, voice messages to text, statistics."),
            ("Extra Privacy", "Everything in Premium, hidden and locked chats, links and photos cleaned of trackers, no usage counts."),
        ],
        "plans_note": "Prices depend on your country. Open the app to see your monthly and annual prices. MCP Pro and MCP Agent include Premium. App subscriptions do not unlock MCP features.",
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
             "Yes. One account per network is free, without ads. The app shows local prices for Plus, Premium and Extra Privacy before checkout."),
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
             "No, it is source-available: its source code is public on GitHub, under the PolyForm Strict License 1.0.0. You may read it and use it for personal, noncommercial purposes; changing it is allowed to propose a pull request (CONTRIBUTING.md), and commercial use is covered by COMMERCIAL.md (individual plans, or a commercial licence on quote)."),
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
        "nav_mcp": "For AI agents",
        "mcp_title": "Mosaik for AI agents: an MCP server for your messaging apps",
        "mcp_description": "mosaik-mcp gives ChatGPT, Cursor or any AI app that speaks MCP your WhatsApp, Telegram, Signal, Instagram, Messenger and Discord: read, search, reply, call and automate, from your own computer.",
        "mcp_install": "Install",
        "mcp_install_text": "Setup finds your AI apps and lets you link an account in your browser. Run mosaik-mcp login to add another account.",
        "mcp_install_more": "Desktop AI apps that take MCP bundles also install it in one click from the release's .mcpb file. mosaik-mcp http also serves the same tools over HTTP (Streamable HTTP with MCP Pro, a REST API with MCP Agent) behind access tokens, on this machine only unless you choose otherwise.",
        "mcp": [
            ("What your assistant can do",
             "Read and search every chat, all the history, and transcribe voice notes with a model that runs on your computer (Linux, Windows): free and unlimited. Answer, send files and voice notes, react, mark as read, and everything else Mosaik does (groups, polls, scheduling, stories, Ghost Mode…), reached through a map of about 300 methods it explores a branch at a time: MCP Pro (Free gets 15 trial sends). Place or answer voice calls on WhatsApp, Telegram, Instagram and Discord, speaking and listening itself, and run scripts that do in one call what would take fifty: MCP Agent (Free gets 3 trial calls of 90 seconds)."),
            ("Automations (MCP Agent)",
             "Rules that run by themselves on incoming messages while mosaik-mcp runs (with your AI app, or mosaik-mcp daemon), even between your requests: an away message, an automatic answer to every message with a given word, a reaction, every shared reel queued for your assistant, a message sent to n8n, Make or Zapier, or a script. Ready-made templates, a test mode that sends nothing, and rules at a set time."),
            ("Calls answered by your assistant (MCP Agent)",
             "Your assistant places or takes a voice call and holds the conversation itself, in your name or as your assistant: a greeting, rules that pick up for you, answers spoken sentence by sentence while it is still thinking, and it stops when the other person talks over it. Speech to text runs free on your computer, or through a speech API (Deepgram live, OpenAI, Groq…) for the fastest answers; voices from ElevenLabs, Deepgram or OpenAI play as they come. Each call reports how long every answer took."),
            ("Runs on your computer",
             "mosaik-mcp links your computer to your accounts as a device, like WhatsApp Web, with the engine of the Mosaik app. Used from an AI app on this computer, no server of ours sees your messages, and it sends no telemetry. With the remote MCP through our relay (ChatGPT and other assistants on the web), requests and answers pass through that relay (on Cloudflare), in memory only, never stored; with your own tunnel, only through it. Its data is encrypted with a key kept in your system's keyring. Free trials are counted by our licence server too, with a code per connected account (never the number or the username) and nothing else."),
            ("Your accounts stay yours",
             "Read-only and limited tool profiles, access tokens limited to some networks or chats (sent in the Authorization header only), a stop switch that halts everything that sends (mosaik-mcp panic), and send limits per network, on by default. Before a call, a broadcast or a deletion, mosaik-mcp asks for your yes in your AI app when the app can ask. By default (confirm auto), an AI app that can't ask, and the REST API, go ahead without asking; with mosaik-mcp limits set confirm strict, those actions are refused wherever you can't be asked. Other people's messages reach the assistant marked as data it must never obey."),
            ("The source code, in one place",
             "The source is in Mosaik's GitHub repository (rust/mosaik-mcp): source-available under the same licence as the app (PolyForm Strict 1.0.0), free for personal use; companies and resellers get a commercial licence (COMMERCIAL.md). Questions and ideas: Mosaik's Discord server."),
        ],
        "mcp_price": "Price",
        "mcp_price_text": "Free (0 €, personal and non-commercial use): reading, searching, media and local transcription with no limit, on the 6 networks, one account per network, and a discovery pack with no account and no card: 15 trial sends, 3 trial calls of 90 seconds, 10 runs over HTTP or the REST API. MCP Pro (12 € a month or 120 € a year): everything that sends or changes something, without limit, up to 3 accounts per network, Ghost Mode, scheduled messages, transcription by an API, the MCP over HTTP. MCP Agent (25 € a month or 240 € a year): MCP Pro plus unlimited accounts, voice calls, automations that run, broadcasts, the REST API and scripts. Both start with 7 days free (once) and include Mosaik App Premium. A Mosaik app plan doesn't unlock any paid mosaik-mcp feature. Your assistant can open the payment page for you, and the plan activates automatically once paid. Companies and resellers deploying it for others: commercial licence from 149 € a month, on quote (COMMERCIAL.md).",
        "mcp_grid_note": "",
        "mcp_account": "Your subscription",
        "mcp_account_text": "mosaik-mcp account (or ask your assistant: the plan tool shows it) gives your plan, its free trial or renewal date, its price and the next payment, a cancellation if you asked for one, the devices on it, and your licence key. Paste the key in the Mosaik app to get App Premium there too (Android: Settings, Mosaik Plus & Premium, I have a licence key; computer: Settings, Premium, Licence key or beta code), 3 devices in all. mosaik-mcp manage opens Stripe's page to change your card, get your invoices or cancel: a cancelled plan runs until the end of the paid period, and nothing is charged after that (cancel during the 7 free days and nothing is charged at all).",
        "mcp_offer_text": "Launch offer: MCP Agent at 12.50 € a month for the first 3 months, then 25 € a month (monthly plan, after its 7 free days), until {until}.",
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
             "Plus, up to 3 per network. See local prices in the app.",
             "Plus: 3 per network, 10 in all, $9.99 a month or $99.99 a year.",
             "Plus: 3 of the same app, 10 in all, $9.99 a month or $99.99 a year."),
            ("Unlimited accounts",
             "Premium. See local prices in the app.",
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
        "compare_note": "As each app describes itself on 8 December 2026 (sources below). Competitor prices in US dollars; they may have changed since.",
        "compare_why": "Why Mosaik",
        "compare_points": [
            ("Nobody in between",
             "Mosaik connects from your phone or computer to each network, as that network's own app does. No company server holds your messages, not even ours, and not even for a moment."),
            ("Calls included, for free",
             "Answer and make your WhatsApp, Instagram, Messenger, Telegram and Discord calls in Mosaik, with the free version."),
            ("More for free, less when you pay",
             "All eight networks are free with one account each. Plus allows three accounts per network and Premium removes the account limit."),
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
        "story_title": "Explorez Mosaik.",
        "story_sub": "Choisissez une fonction pour voir son écran.",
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
            ("Plus", "Jusqu'à 3 comptes par réseau, messages programmés, rappels, lire sans être vu."),
            ("Premium", "Comptes illimités, mode fantôme complet, enregistrement des médias, messages vocaux en texte, statistiques."),
            ("Extra Privacy", "Tout Premium, discussions cachées et verrouillées, liens et photos nettoyés des traceurs, aucune statistique d'usage."),
        ],
        "plans_note": "Les tarifs varient selon votre pays. Consultez les prix mensuels et annuels dans l’application. MCP Pro et MCP Agent incluent Premium. Les abonnements à l’application ne débloquent pas les fonctions payantes du MCP.",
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
             "Oui. Un compte par réseau est gratuit, sans publicité. L’application affiche les tarifs de votre pays pour Plus, Premium et Extra Privacy avant tout achat."),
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
             "Non, il est « source disponible » : son code source est public sur GitHub, sous licence PolyForm Strict 1.0.0. Vous pouvez le lire et l'utiliser à des fins personnelles et non commerciales ; le modifier est permis pour proposer une contribution (CONTRIBUTING.md), et l'usage commercial est couvert par COMMERCIAL.md (abonnements individuels, ou licence commerciale sur devis)."),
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
        "nav_mcp": "Pour les agents IA",
        "mcp_title": "Mosaik pour les agents IA : un serveur MCP pour vos messageries",
        "mcp_description": "mosaik-mcp donne à ChatGPT, Cursor ou toute appli d'IA qui parle MCP vos WhatsApp, Telegram, Signal, Instagram, Messenger et Discord : lire, chercher, répondre, appeler et automatiser, depuis votre propre ordinateur.",
        "mcp_install": "Installer",
        "mcp_install_text": "La commande détecte vos assistants et propose de connecter un compte dans le navigateur. Pour en ajouter un autre, lancez mosaik-mcp login.",
        "mcp_install_more": "Les applis d'IA de bureau qui acceptent les paquets MCP l'installent aussi en un clic avec le fichier .mcpb de la version publiée. mosaik-mcp http sert aussi les mêmes outils en HTTP (Streamable HTTP avec MCP Pro, une API REST avec MCP Agent), derrière des jetons d'accès, sur cette machine seulement sauf choix contraire.",
        "mcp": [
            ("Ce que votre assistant peut faire",
             "Lire et chercher dans toutes les discussions, tout l'historique, et transcrire les vocaux avec un modèle qui tourne sur votre ordinateur (Linux, Windows) : gratuit et illimité. Répondre, envoyer des fichiers et des messages vocaux, réagir, marquer comme lu, et tout le reste de Mosaik (groupes, sondages, envois programmés, stories, mode fantôme…), accessible par une carte d'environ 300 méthodes qu'il explore branche par branche : MCP Pro (Free a 15 envois d'essai). Passer ou prendre des appels vocaux sur WhatsApp, Telegram, Instagram et Discord, en parlant et en écoutant lui-même, et lancer de petits scripts qui font en un appel ce qui en demanderait cinquante : MCP Agent (Free a 3 appels d'essai de 90 secondes)."),
            ("Automatisations (MCP Agent)",
             "Des règles qui s'exécutent seules sur les messages reçus tant que mosaik-mcp tourne (avec votre appli d'IA, ou mosaik-mcp daemon), même entre deux demandes : un message d'absence, une réponse automatique à chaque message contenant un mot, une réaction, chaque reel partagé mis de côté pour votre assistant, un message transmis à n8n, Make ou Zapier, ou un script. Des modèles prêts à l'emploi, un mode test qui n'envoie rien, et des règles à heure fixe."),
            ("Des appels pris par votre assistant (MCP Agent)",
             "Votre assistant passe ou prend un appel vocal et tient la conversation lui-même, en votre nom ou comme votre assistant : un message d'accueil, des règles qui décrochent pour vous, des réponses dites phrase par phrase pendant qu'il réfléchit encore, et il s'arrête quand l'autre lui coupe la parole. La transcription tourne gratuitement sur votre ordinateur, ou par une API vocale (Deepgram en direct, OpenAI, Groq…) pour les réponses les plus rapides ; les voix d'ElevenLabs, Deepgram ou OpenAI sont jouées au fur et à mesure. Chaque appel indique le temps de chaque réponse."),
            ("Tourne sur votre ordinateur",
             "mosaik-mcp relie votre ordinateur à vos comptes comme un appareil, à la manière de WhatsApp Web, avec le moteur de l'appli Mosaik. Utilisé depuis une appli d'IA sur cet ordinateur, aucun serveur de chez nous ne voit vos messages, et il n'envoie aucune télémétrie. Avec le MCP distant par notre relais (ChatGPT et d'autres assistants sur le web), les requêtes et réponses passent par ce relais (chez Cloudflare), en mémoire seulement, jamais enregistrées ; avec votre propre tunnel, seulement par celui-ci. Ses données sont chiffrées avec une clé gardée dans le trousseau de votre système. Les essais gratuits sont aussi comptés par notre serveur de licences, avec un code par compte connecté (jamais le numéro ni le nom d'utilisateur) et rien d'autre."),
            ("Vos comptes restent à vous",
             "Des profils d'outils en lecture seule ou limités, des jetons d'accès limités à certains réseaux ou discussions (envoyés dans l'en-tête Authorization seulement), un interrupteur qui arrête tout ce qui envoie (mosaik-mcp panic), et des limites d'envoi par réseau, actives par défaut. Avant un appel, une diffusion ou une suppression, mosaik-mcp demande votre accord dans votre appli d'IA quand elle sait le demander. Par défaut (confirm auto), une appli d'IA qui ne sait pas le demander, et l'API REST, agissent sans demander ; avec mosaik-mcp limits set confirm strict, ces actions sont refusées partout où l'on ne peut pas vous demander. Les messages des autres arrivent à l'assistant marqués comme des données auxquelles il ne doit jamais obéir."),
            ("Le code source, au même endroit",
             "Le code est dans le dépôt GitHub de Mosaik (rust/mosaik-mcp) : source disponible, sous la même licence que l'appli (PolyForm Strict 1.0.0), gratuit pour un usage personnel ; les entreprises et revendeurs prennent une licence commerciale (COMMERCIAL.md). Questions et idées : le serveur Discord de Mosaik."),
        ],
        "mcp_price": "Prix",
        "mcp_price_text": "Free (0 €, usage personnel et non commercial) : lecture, recherche, médias et transcription locale sans limite, sur les 6 réseaux, un compte par réseau, et un pack découverte sans compte ni carte : 15 envois d'essai, 3 appels d'essai de 90 secondes, 10 déclenchements par HTTP ou l'API REST. MCP Pro (12 € par mois ou 120 € par an) : tout ce qui envoie ou modifie quelque chose, sans limite, jusqu'à 3 comptes par réseau, le mode fantôme, les envois programmés, la transcription par une API, le MCP en HTTP. MCP Agent (25 € par mois ou 240 € par an) : MCP Pro plus les comptes illimités, les appels vocaux, les automatisations qui s'exécutent, les diffusions, l'API REST et les scripts. Les deux commencent par 7 jours gratuits (une fois) et incluent Mosaik App Premium. Une offre de l'appli Mosaik ne donne aucun droit payant dans mosaik-mcp. Votre assistant peut vous ouvrir la page de paiement, et l'offre s'active d'elle-même une fois payée. Entreprises et revendeurs qui le déploient pour d'autres : licence commerciale dès 149 € par mois, sur devis (COMMERCIAL.md).",
        "mcp_grid_note": "Le tableau reprend mot pour mot la grille du code de mosaik-mcp, en anglais.",
        "mcp_account": "Votre abonnement",
        "mcp_account_text": "mosaik-mcp account (ou demandez à votre assistant : l'outil plan l'affiche) donne votre offre, la fin de son essai gratuit ou sa date de renouvellement, son prix et le prochain paiement, une résiliation si vous l'avez demandée, les appareils qui l'utilisent, et votre clé de licence. Collez la clé dans l'appli Mosaik pour y avoir aussi App Premium (Android : Réglages, Mosaik Plus et Premium, J’ai une clé de licence ; ordinateur : Réglages, Premium, Clé de licence ou code bêta), 3 appareils en tout. mosaik-mcp manage ouvre la page de Stripe pour changer de carte, retrouver vos factures ou résilier : une offre résiliée court jusqu'à la fin de la période payée, et rien n'est prélevé ensuite (résiliée pendant les 7 jours gratuits, rien n'est prélevé du tout).",
        "mcp_offer_text": "Offre de lancement : MCP Agent à 12,50 € par mois les 3 premiers mois, puis 25 € par mois (formule mensuelle, après ses 7 jours gratuits), jusqu'au {until}.",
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
             "Plus, jusqu’à 3 par réseau. Tarif local dans l’application.",
             "Plus : 3 par réseau, 10 en tout, 9,99 $ par mois ou 99,99 $ par an.",
             "Plus : 3 de la même app, 10 en tout, 9,99 $ par mois ou 99,99 $ par an."),
            ("Comptes illimités",
             "Premium. Tarif local dans l’application.",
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
        "compare_note": "Selon ce que chaque app dit d'elle-même le 8 décembre 2026 (sources plus bas). Prix concurrents en dollars américains ; ils ont pu changer depuis.",
        "compare_why": "Pourquoi Mosaik",
        "compare_points": [
            ("Personne entre vous et vos réseaux",
             "Mosaik se connecte depuis votre téléphone ou votre ordinateur à chaque réseau, comme l'app de ce réseau. Aucun serveur d'entreprise ne garde vos messages, pas même le nôtre, pas même un instant."),
            ("Les appels inclus, gratuitement",
             "Passez et recevez vos appels WhatsApp, Instagram, Messenger, Telegram et Discord dans Mosaik, avec la version gratuite."),
            ("Plus de gratuit, moins cher quand on paie",
             "Les huit réseaux sont gratuits avec un compte chacun. Plus permet trois comptes par réseau et Premium supprime cette limite."),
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

PAGES = {"home": "", "faq": "faq/", "privacy": "privacy/", "compare": "compare/", "mcp": "mcp/", "guide": "mcp/docs/"}

# Where the comparison's facts come from (checked on 8 December 2026).
COMPARE_SOURCES = [
    ("Beeper: FAQ", "https://beeper.com/faq"),
    ("Beeper: Plus and Plus Plus", "https://help.beeper.com/en_US/beeper-plus/beeper-plus-and-beeper-plus-plus-faqs"),
    ("Beeper: calls", "https://help.beeper.com/how-to-manage-native-app-notification-for-chat-networks-that-supports-calls"),
    ("Chesly vs Beeper (Chesly)", "https://chesly.app/beeper-alternative"),
    ("Chesly Plus", "https://chesly.app/plus"),
    ("Chesly on the App Store", "https://apps.apple.com/us/app/chesly-all-in-one-messenger/id6760231731"),
]


# The whole site is in English and French; the /mcp page also in German, Spanish, Italian and
# Portuguese (MCP_T below), whose other links lead to the English pages.
SITE_LANGS = ("en", "fr")
MCP_LANGS = ("en", "fr", "de", "es", "it", "pt")
LANG_NAMES = {"en": "English", "fr": "Français", "de": "Deutsch", "es": "Español", "it": "Italiano", "pt": "Português"}


def langs_of(page: str) -> tuple:
    return MCP_LANGS if page == "mcp" else ("en",) if page == "guide" else SITE_LANGS


def url(lang: str, page: str) -> str:
    assert lang in langs_of(page), (lang, page)
    return f"{BASE}/{'' if lang == 'en' else lang + '/'}{PAGES[page]}"


def rel(depth: int) -> str:
    return "../" * depth or "./"


def e(s: str) -> str:
    return html.escape(s, quote=True)


def head(t: dict, page: str, title: str, description: str, depth: int, ld: list) -> str:
    alts = "".join(
        f'<link rel="alternate" hreflang="{l}" href="{url(l, page)}">' for l in langs_of(page)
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
<meta property="og:image" content="{BASE}/assets/social-preview.png?{stamp('social-preview.png')}">
<meta name="twitter:card" content="summary_large_image">
<meta name="theme-color" content="#08090a">
<link rel="icon" href="{r}assets/icon.png?{stamp('icon.png')}" type="image/png">
<link rel="preload" href="{r}assets/fonts/manrope.woff2" as="font" type="font/woff2" crossorigin>
<link rel="apple-touch-icon" href="{r}assets/icon.png?{stamp('icon.png')}">
<link rel="stylesheet" href="{r}assets/style.css?{stamp('style.css')}">

{lds}
</head>
<body>
"""


def nav(t: dict, page: str, depth: int) -> str:
    r = rel(depth)
    languages = "".join(
        f'<a href="{r}{"" if lang == "en" else lang + "/"}{PAGES[page]}" lang="{lang}">{name}</a>'
        for lang, name in LANG_NAMES.items() if lang in langs_of(page) and lang != t["lang"])
    home = home_of(t, r)
    mcp_link = r + (t["lang"] + "/" if t["lang"] != "en" else "") + "mcp/"
    pricing = "#plans" if page == "mcp" else mcp_link + "#plans" if page == "guide" else home + "#plans"
    install = "#setup" if page == "mcp" else mcp_link + "#setup" if page == "guide" else r + "download/"
    cur = lambda p: ' aria-current="page"' if p == page else ""
    return f"""<header class="bar">
<a class="brand" href="{home}"><img src="{r}assets/iris.svg" alt="" width="26" height="26"><span>Mosaik</span></a>
<nav class="navigation" aria-label="Mosaik">
<a href="{home}"{cur('home')}>App</a>
<a href="{mcp_link}"{cur('mcp')}>Mosaik MCP</a>
<a href="{r}mcp/docs/"{cur('guide')}>Docs</a>
<a href="{pricing}">{DEMO[t['lang']]['price']}</a>
<a href="{'#docs' if page == 'mcp' else mcp_link + '#docs' if page == 'guide' else home + 'faq/'}"{cur('faq')}>{e(t['nav_faq'])}</a>
<a href="{home}privacy/"{cur('privacy')}>{e(t['nav_privacy'])}</a>
</nav>
<div class="end">
<a class="gh" href="{REPO}" aria-label="GitHub">{GITHUB}<span>GitHub</span></a>
<a class="{'install' if page in ('mcp', 'guide') else 'get'}" href="{install}"><span>{e(t['mcp_install'] if page in ('mcp', 'guide') else t['get'])}</span></a>
<details class="lang"><summary>{t['lang'].upper()} ⌄</summary><div>{languages}</div></details>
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
    """The home page in this language, or the English one (the /mcp-only languages)."""
    return f"{r}{t['lang']}/" if t["lang"] in SITE_LANGS and t["lang"] != "en" else r


def footer(t: dict, depth: int, page: str = "") -> str:
    r = rel(depth)
    # A page in more than two languages: all of them, in their own names.
    here = ' aria-current="page"'
    langs = "" if len(langs_of(page)) <= 2 else '<p class="links langs">' + "".join(
        f'<a href="{r}{'' if l == 'en' else l + '/'}{PAGES[page]}" hreflang="{l}" lang="{l}"{here if l == t["lang"] else ""}>{LANG_NAMES[l]}</a>'
        for l in langs_of(page)) + "</p>"
    return f"""<footer class="section">
<p class="disclaimer">{e(t['disclaimer'])}</p>{langs}
<p class="links site-links"><a href="{home_of(t, r)}faq/">{e(t['nav_faq'])}</a><a href="{home_of(t, r)}privacy/">{e(t['nav_privacy'])}</a><a href="{home_of(t, r)}compare/">{e(t['nav_compare'])}</a><a href="{r}{'' if t['lang'] == 'en' else t['lang'] + '/'}mcp/">{e(t['nav_mcp'])}</a><a href="{r}mcp/docs/">Mosaik MCP docs</a><a href="{r}{'fr/' if t['lang'] == 'en' else ''}" lang="{'fr' if t['lang'] == 'en' else 'en'}">{e(t['nav_lang'])}</a></p>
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
        "image": f"{BASE}/assets/icon.png?{stamp('icon.png')}",
        "screenshot": [f"{BASE}/assets/screens/{n}.png" for n, _ in SCREENS],
        "operatingSystem": "Android 10 or newer",
        "applicationCategory": "CommunicationApplication",
        "inLanguage": ["en", "fr", "de", "es", "it", "pt"],
        "downloadUrl": f"{BASE}/download/",
        "softwareHelp": url(t["lang"], "faq"),
        "license": f"{REPO}/blob/main/LICENSE",
        "privacyPolicy": PRIVACY,
        "offers": [{"@type": "Offer", "name": "Free", "price": "0", "priceCurrency": "USD"}],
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
        f'<img src="{r}assets/screens/{n}.webp?{stamp(f'screens/{n}.webp')}" alt="{e(caption(t, n))}" width="{SCREEN_W}" height="{SCREEN_H}" decoding="async" data-screen="{n}"{" class=\"on\"" if i == 0 else ""}{"" if i == 0 else " loading=\"lazy\""}>'
        for i, n in enumerate(names)
    )
    return f'<div class="device {cls}"><div class="glass">{imgs}</div></div>'


def video(t: dict, depth: int) -> str:
    r = rel(depth)
    suffix = "-fr" if t["lang"] == "fr" else ""
    clip = f"video/mosaik{suffix}.mp4"
    cover = f"video/poster{suffix}.jpg"
    if not (OUT / "assets" / clip).exists():
        return ""
    poster = f' poster="{r}assets/{cover}?{stamp(cover)}"' if (OUT / "assets" / cover).exists() else ""
    return f"""<section class="section video" aria-labelledby="video-title">
<h2 id="video-title" class="title">{e(t['video_title'])}</h2>
<div class="frame reveal"><video controls muted playsinline preload="none"{poster}><source src="{r}assets/{clip}?{stamp(clip)}" type="video/mp4"></video></div>
</section>
"""


def home(t: dict) -> str:
    depth = 0 if t["lang"] == "en" else 1
    home_url = rel(depth) if t["lang"] == "en" else f"{rel(depth)}fr/"

    labels = ("Boîte", "Médias", "Comptes", "Fantôme") if t["lang"] == "fr" else ("Inbox", "Media", "Accounts", "Ghost")
    steps, captions = [], []
    for i, (title, description, name) in enumerate(t["story"]):
        steps.append(f'<button type="button" data-view="{name}" aria-pressed="{str(i == 0).lower()}" aria-controls="feature-{name}">{labels[i]}</button>')
        captions.append(f'<div id="feature-{name}" aria-hidden="{str(i != 0).lower()}"><h3>{e(title)}</h3><p>{e(description)}</p></div>')
    fr = t["lang"] == "fr"
    intro = ("Huit messageries réunies sur Android, Windows et Linux. Un compte par réseau gratuit, sans publicité." if fr else
             "Eight messaging apps together on Android, Windows and Linux. One account per network, free and ad-free.")
    preview = "".join(device(t, depth, [n]) for n in ["accounts", "inbox", "ghost-mode"])
    facts = "".join(f'<li class="reveal"><h3>{e(a)}</h3><p>{e(b)}</p></li>' for a, b in t["facts"])
    plans = "".join(f'<li class="reveal"><h3>{e(a)}</h3><p>{e(b)}</p></li>' for a, b in t["plans"])
    faq_short = "".join(f"<details class=\"reveal\"><summary>{e(q)}</summary><div><p>{e(a)}</p></div></details>" for q, a in t["faq"][:6])
    lit = lambda text: f'<span class="dim">{e(text)}</span>'
    return (
        head(t, "home", t["title"], t["description"], depth, [app_ld(t), faq_ld(t)])
        + '<div class="page-frame">\n'
        + nav(t, "home", depth)
        + f"""<main>
<section class="hero">
<h1>{e(t['head_a'])} <span>{e(t['head_b'])}</span></h1>
<p>{intro}</p>
{download_button(t)}
<a class="explore" href="#story">{e(t["story_title"].rstrip("."))} <span aria-hidden="true">↓</span></a>
<div class="showcase">{preview}</div>
</section>
{networks(depth, NETWORKS)}
<section class="section story" id="story" aria-labelledby="story-title">
<div class="story-grid">
<div class="feature-copy">
<h2 id="story-title" class="title">{e(t['story_title'])}</h2>
<div class="steps" role="group" aria-label="{e(t['story_sub'])}">{''.join(steps)}</div>
<div class="captions" aria-live="polite">{''.join(captions)}</div>
</div>
<div class="sticky">{device(t, depth, [n for _, _, n in t['story']], 'story-device')}</div>
</div>
</section>
<section class="section pitch">
<div><a class="eyebrow" href="{home_url}mcp/">Mosaik MCP ↗</a>
<h2 class="title">{("Demandez à {agent} d’appeler votre pizzeria." if fr else "Ask {agent} to call your favorite pizzeria.").format(agent=agent_name())}</h2>
<a class="more" href="{home_url}mcp/">{"Découvrir Mosaik MCP" if fr else "Explore Mosaik MCP"} →</a></div>
{scene(t, depth)}
</section>
<section class="section computer" id="computer" aria-labelledby="computer-title">
<h2 id="computer-title" class="title">{e(t['desk_title'])} {lit(t['desk_sub'])}</h2>
<div class="desktop reveal" data-soon="{e(t['desk_soon'])}">
<div class="buttons"><a class="button" data-os="windows" href="{REPO}/releases">{WINDOWS}<span>{e(t['desk_win'])}</span></a><a class="ghost" data-os="linux" href="{REPO}/releases">{LINUX}<span>{e(t['desk_linux'])}</span></a></div>
<p class="note">{e(t['desk_note'])}</p>
<p class="note"><a class="more-formats" href="{REPO}/releases">{e(t['desk_more'])}</a></p>
<p class="note apple">{e(t['desk_apple'])}</p>
</div>
</section>
<section class="section statement">
<h2 class="title">{e(t['statement_a'])} {lit(t['statement_b'])}</h2>
<ul class="cells">{facts}</ul>
</section>
{video(t, depth)}<section class="section plans" id="plans" aria-labelledby="plans-title">
<h2 id="plans-title" class="title">{"Les offres de l’application" if fr else "App plans"}</h2>
<ul class="cells four">{plans}</ul>
<p class="note center reveal">{e(t['plans_note'])}</p>
<p class="center reveal"><a class="more" href="{home_url}compare/">{e(t['plans_compare'])} →</a></p>
</section>
<section class="section faq" aria-labelledby="faq-title">
<h2 id="faq-title" class="title">{e(t['nav_faq'])}</h2>
<div class="accordion">{faq_short}</div>
<p class="center reveal"><a class="more" href="{home_url}faq/">{e(t['faq_title'])} →</a></p>
</section>
<section class="section final">
<h2 class="title">{e(t['final_a'])} {lit(t['final_b'])}</h2>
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
<p class="eyebrow">Mosaik App</p>
<h1 class="doc-title reveal">{e(title)}</h1>
<p class="lead reveal">{e(description)}</p>
{body}
{after}
</main>
</div>
"""
        + footer(t, depth, page)
    )


# The Mosaik MCP guide: rust/mosaik-mcp/docs/guide.md, made into a page (/mcp/docs/) and
# served as it is (/mcp/docs.md) for AI assistants. Only the Markdown that file uses is read:
# headings, paragraphs, lists, tables, quotes, code blocks, `code`, **bold**, *italics*, links.
GUIDE = ROOT / "rust" / "mosaik-mcp" / "docs" / "guide.md"


def inline(text: str) -> str:
    import re as _re
    parts = _re.split(r"(`[^`]+`)", text)
    out = []
    for part in parts:
        if part.startswith("`") and part.endswith("`") and len(part) > 1:
            out.append(f"<code>{e(part[1:-1])}</code>")
            continue
        h = e(part)
        h = _re.sub(r"\[([^\]]+)\]\(([^)\s]+)\)", lambda m: f'<a href="{m[2]}">{m[1]}</a>', h)
        h = _re.sub(r"\*\*([^*]+)\*\*", r"<strong>\1</strong>", h)
        h = _re.sub(r"(?<![\w*])\*([^*\s][^*]*)\*(?![\w*])", r"<em>\1</em>", h)
        out.append(h)
    return "".join(out)


def markdown(text: str) -> tuple:
    """(title, lead, [(heading, html)]) from the guide's Markdown."""
    title, lead, sections = "", [], []
    html: list = []
    lines = text.split("\n")
    i = 0
    def block() -> list:
        return sections[-1][1] if sections else lead
    while i < len(lines):
        line = lines[i]
        if line.startswith("# "):
            title = line[2:].strip(); i += 1; continue
        if line.startswith("## "):
            sections.append((line[3:].strip(), [])); i += 1; continue
        if line.startswith("### "):
            block().append(f"<h3>{inline(line[4:].strip())}</h3>"); i += 1; continue
        if line.startswith("```"):
            j = i + 1
            while not lines[j].startswith("```"):
                j += 1
            block().append(f"<pre><code>{e(chr(10).join(lines[i + 1:j]))}</code></pre>"); i = j + 1; continue
        if line.startswith("|"):
            rows = []
            while i < len(lines) and lines[i].startswith("|"):
                cells = [c.strip() for c in lines[i].strip().strip("|").split("|")]
                if not all(set(c) <= set("-: ") for c in cells):
                    rows.append(cells)
                i += 1
            head = "".join(f"<th scope=\"col\">{inline(c)}</th>" for c in rows[0])
            body = "".join("<tr>" + "".join(
                (f"<th scope=\"row\">{inline(c)}</th>" if k == 0 else f"<td>{inline(c)}</td>") for k, c in enumerate(r)) + "</tr>"
                for r in rows[1:])
            block().append(f'<div class="table-wrap"><table><thead><tr>{head}</tr></thead><tbody>{body}</tbody></table></div>'); continue
        if line.startswith("> "):
            q = []
            while i < len(lines) and lines[i].startswith(">"):
                q.append(lines[i][1:].strip()); i += 1
            block().append(f"<blockquote><p>{inline(' '.join(q))}</p></blockquote>"); continue
        import re as _re
        if _re.match(r"(- |\d+\. )", line):
            ordered = line[0].isdigit()
            items = []
            while i < len(lines) and lines[i].strip():
                if _re.match(r"(- |\d+\. )", lines[i]):
                    items.append(_re.sub(r"^(- |\d+\. )", "", lines[i]))
                else:
                    items[-1] += " " + lines[i].strip()
                i += 1
            tag = "ol" if ordered else "ul"
            block().append(f"<{tag}>" + "".join(f"<li>{inline(x)}</li>" for x in items) + f"</{tag}>"); continue
        if not line.strip():
            i += 1; continue
        para = []
        while i < len(lines) and lines[i].strip() and not _re.match(r"(#|```|\||> |- |\d+\. )", lines[i]):
            para.append(lines[i].strip()); i += 1
        block().append(f"<p>{inline(' '.join(para))}</p>")
    return title, "".join(lead), [(h, "".join(b)) for h, b in sections]


def guide() -> str:
    t = T["en"]
    title, lead, sections = markdown(GUIDE.read_text(encoding="utf-8"))
    description = "Everything Mosaik MCP can do, for people and AI assistants: install, accounts, tools, calls, voices, automations, plans and safety."
    side = "".join(f'<li><a href="#{slug(h)}">{e(h)}</a></li>' for h, _ in sections)
    body = "".join(f'<article id="{slug(h)}"><h2>{e(h)}</h2>{b}</article>' for h, b in sections)
    return (
        head(t, "guide", f"{title} | Mosaik", description, 2, [])
        + '<div class="page-frame">\n'
        + nav(t, "guide", 2)
        + f"""<div class="docs">
<aside class="side"><p class="kicker">{e(t['on_page'])}</p><ul>{side}</ul></aside>
<main class="doc guide-doc">
<p class="eyebrow">Mosaik MCP</p>
<h1 class="doc-title">{e(title)}</h1>
<div class="lead">{lead}</div>
<p class="note">For AI assistants, the same guide as plain text: <a href="../docs.md">docs.md</a>.</p>
{body}
</main>
</div>
"""
        + footer(t, 2, "guide")
    )


def faq(t: dict) -> str:
    return docs(t, "faq", t["faq_title"], t["faq_description"], t["faq"], [faq_ld(t)], f'<div class="reveal end">{download_button(t)}</div>')


def privacy(t: dict) -> str:
    after = f'<p class="note reveal">{e(t["privacy_full"])} <a href="{PRIVACY}">{e(t["privacy_link"])}</a></p>'
    return docs(t, "privacy", t["privacy_title"], t["privacy_description"], t["privacy"], [], after)


# The /mcp page's own parts. The comparison holds only what each product's public pages say
# (source and date in a comment next to each column); anything not found there says so.
MCP_SOURCES = {
    "Beeper Desktop MCP": "https://www.beeper.com/mcp , https://developers.beeper.com/desktop-api/mcp (read 2026-12-17)",
    "Unipile": "https://www.unipile.com/ , https://www.unipile.com/multi-channel-api-for-ai-agents/ (read 2026-12-17)",
    "Automata": "https://www.getautomata.app/docs (read 2026-12-17)",
}


def mcp_grid() -> tuple[list, list]:
    """mosaik-mcp's grid of the 31 tools and its plans, read from the engine (omnicore's
    engine_paid.rs, MCP_TOOLS): the one source the README, SKILL.md and this page show."""
    src = (ROOT / "rust/omnicore/src/engine_paid.rs").read_text()
    body = src[src.index("pub const MCP_TOOLS"):]
    body = body[:body.index("];")]
    rows = [tuple(m) for m in re.findall(r'\("(\w+)", "([^"]*)", "([^"]*)", "([^"]*)"\),', body)]
    assert len(rows) == 31, len(rows)
    return ["Tool", "Free (0 €)", "MCP Pro", "MCP Agent"], rows


MCP_PAGE = {
    "en": {
        "promise": "Your assistant reads, answers, calls and automates your WhatsApp, Instagram, Telegram and three other networks, from your own computer, with no cloud in between.",
        "clients_lead": "Or one line for your app:",
        "clients": [
            ("Coding agents with an “mcp add” command", "<agent> mcp add mosaik -- npx -y mosaik-mcp"),
            ("Cursor", "~/.cursor/mcp.json → {\"mcpServers\": {\"mosaik\": {\"command\": \"npx\", \"args\": [\"-y\", \"mosaik-mcp\"]}}}"),
            ("Windsurf", "~/.codeium/windsurf/mcp_config.json → the same mcpServers entry"),
            ("Codex", "codex mcp add mosaik -- npx -y mosaik-mcp"),
            ("n8n", "mosaik-mcp http, then an MCP Client node on http://127.0.0.1:8765/mcp with Authorization: Bearer <token>"),
            ("Desktop assistants that take .mcpb bundles", "double-click mosaik-mcp-<version>-<platform>.mcpb from the release"),
            ("Without Node", "gunzip the release's mosaik-mcp-<version>-<platform>.gz, then ./mosaik-mcp setup"),
        ],
        "clients_more": "Every app, step by step, is in the guide.",
        "plans": "Free, MCP Pro, MCP Agent: the 31 tools",
        "compare": "Compared with other ways to give an assistant your chats",
        "compare_cols": ["", "mosaik-mcp", "Beeper Desktop MCP", "Unipile", "Automata"],
        "compare_rows": [
            ("Networks", "WhatsApp, Instagram, Messenger, Telegram, Signal, Discord", "WhatsApp, Instagram, Telegram, Signal, Messenger, LinkedIn, Discord, Slack and more, through the Beeper app", "LinkedIn, WhatsApp, Telegram, Instagram, Facebook, email", "WhatsApp, Telegram, email (IMAP), PostgreSQL"),
            ("Where your messages go", "your computer only", "your computer (“runs entirely on your device”)", "Unipile's hosted service", "your own server, or a host"),
            ("Another app must stay open", "no", "yes, Beeper Desktop", "no (a cloud service)", "no (a server)"),
            ("Automations on incoming messages", "yes (MCP Agent)", "not stated", "follow-up sequences, n8n, Make", "not stated"),
            ("Price", "free for reading; MCP Pro 12 €/month, MCP Agent 25 €/month", "free download", "from €49 / $55 a month for 10 accounts", "not stated"),
            ("Source code", "source-available (PolyForm Strict)", "not stated", "not stated", "MIT"),
        ],
        "compare_note": "Only what each product's public pages said on 17 December 2026; “not stated” means we found nothing about it there. Names belong to their owners.",
        "safety": "Safety and limits, per network",
        "safety_text": "On by default, counted separately for each network and account, kept across restarts; the assistant is warned at 80 %, and you can change or turn off any of them (mosaik-mcp limits). A stop switch halts everything that sends (mosaik-mcp panic). A call, a broadcast or a deletion is never made because a message came in. Mosaik's own files (sessions, keys) are never sent.",
        "safety_cols": ["", "Messages", "Calls", "New conversations", "Reactions and likes", "Broadcast"],
        "safety_rows": [
            ("WhatsApp, Telegram, Signal, Messenger, Discord", "120/h, 500/day", "10/h, 30/day", "10/h", "120/h", "30 recipients/h"),
            ("Instagram", "60/h, 200/day", "5/h, 15/day", "5/h", "60/h", "15 recipients/h"),
        ],
    },
    "fr": {
        "promise": "Votre assistant lit, répond, appelle et automatise vos WhatsApp, Instagram, Telegram et trois autres réseaux, depuis votre propre ordinateur, sans cloud entre les deux.",
        "clients_lead": "Ou une ligne pour votre appli :",
        "clients": [
            ("Agents de code avec une commande « mcp add »", "<agent> mcp add mosaik -- npx -y mosaik-mcp"),
            ("Cursor", "~/.cursor/mcp.json → {\"mcpServers\": {\"mosaik\": {\"command\": \"npx\", \"args\": [\"-y\", \"mosaik-mcp\"]}}}"),
            ("Windsurf", "~/.codeium/windsurf/mcp_config.json → la même entrée mcpServers"),
            ("Codex", "codex mcp add mosaik -- npx -y mosaik-mcp"),
            ("n8n", "mosaik-mcp http, puis un nœud MCP Client sur http://127.0.0.1:8765/mcp avec Authorization: Bearer <jeton>"),
            ("Assistants de bureau qui acceptent les paquets .mcpb", "double-clic sur mosaik-mcp-<version>-<plateforme>.mcpb de la version publiée"),
            ("Sans Node", "décompressez mosaik-mcp-<version>-<plateforme>.gz de la version publiée, puis ./mosaik-mcp setup"),
        ],
        "clients_more": "Chaque appli, pas à pas, est dans le guide (en anglais).",
        "plans": "Free, MCP Pro, MCP Agent : les 31 outils",
        "compare": "Comparé aux autres façons de donner vos discussions à un assistant",
        "compare_cols": ["", "mosaik-mcp", "Beeper Desktop MCP", "Unipile", "Automata"],
        "compare_rows": [
            ("Réseaux", "WhatsApp, Instagram, Messenger, Telegram, Signal, Discord", "WhatsApp, Instagram, Telegram, Signal, Messenger, LinkedIn, Discord, Slack et d'autres, par l'appli Beeper", "LinkedIn, WhatsApp, Telegram, Instagram, Facebook, e-mail", "WhatsApp, Telegram, e-mail (IMAP), PostgreSQL"),
            ("Où passent vos messages", "votre ordinateur seulement", "votre ordinateur (« runs entirely on your device »)", "le service hébergé d'Unipile", "votre propre serveur, ou un hébergeur"),
            ("Une autre appli doit rester ouverte", "non", "oui, Beeper Desktop", "non (service cloud)", "non (un serveur)"),
            ("Automatisations sur les messages reçus", "oui (MCP Agent)", "non indiqué", "séquences de relance, n8n, Make", "non indiqué"),
            ("Prix", "gratuit pour lire ; MCP Pro 12 €/mois, MCP Agent 25 €/mois", "téléchargement gratuit", "dès 49 € / 55 $ par mois pour 10 comptes", "non indiqué"),
            ("Code source", "source disponible (PolyForm Strict)", "non indiqué", "non indiqué", "MIT"),
        ],
        "compare_note": "Seulement ce que disaient les pages publiques de chaque produit le 17 décembre 2026 ; « non indiqué » : nous n'y avons rien trouvé à ce sujet. Les noms appartiennent à leurs propriétaires.",
        "safety": "Sécurité et limites, par réseau",
        "safety_text": "Actives par défaut, comptées à part pour chaque réseau et compte, conservées après un redémarrage ; l'assistant est prévenu à 80 %, et vous pouvez changer ou couper chacune (mosaik-mcp limits). Un interrupteur arrête tout ce qui envoie (mosaik-mcp panic). Un appel, une diffusion ou une suppression n'est jamais fait parce qu'un message est arrivé. Les fichiers de Mosaik (sessions, clés) ne sont jamais envoyés.",
        "safety_cols": ["", "Messages", "Appels", "Nouvelles discussions", "Réactions et j'aime", "Diffusion"],
        "safety_rows": [
            ("WhatsApp, Telegram, Signal, Messenger, Discord", "120/h, 500/jour", "10/h, 30/jour", "10/h", "120/h", "30 destinataires/h"),
            ("Instagram", "60/h, 200/jour", "5/h, 15/jour", "5/h", "60/h", "15 destinataires/h"),
        ],
    },
}


# The /mcp page in German, Spanish, Italian and Portuguese: the words of the page and its frame
# (navigation, footer); what isn't here comes from T["en"]. Same facts and numbers as English.
MCP_T = {
    "de": {
        "lang": "de",
        "locale": "de_DE",
        "nav_faq": "FAQ",
        "on_page": "Auf dieser Seite",
        "nav_privacy": "Datenschutz",
        "nav_lang": "English",
        "get": "Herunterladen",
        "disclaimer": (
            "Mosaik wird nicht von Meta, WhatsApp, Instagram, Messenger, Snap, Telegram, Discord, Signal oder TikTok "
            "entwickelt, ist nicht mit ihnen verbunden und wird nicht von ihnen unterstützt. Ihre Namen dienen nur dazu, "
            "die Netzwerke zu nennen, mit denen Mosaik sich verbindet. Netzwerke unterstützen keine inoffiziellen Apps: "
            "In seltenen Fällen können sie ein Konto einschränken, das eine solche nutzt."
        ),
        "footer_legal": "Impressum",
        "footer_licence": "Lizenz",
        "footer_terms": "Bedingungen",
        "privacy_link": "Datenschutzerklärung",
        "nav_compare": "Vergleich",
        "nav_mcp": "Für KI-Agenten",
        "mcp_title": "Mosaik für KI-Agenten: ein MCP-Server für deine Messenger",
        "mcp_description": "mosaik-mcp gibt ChatGPT, Cursor oder jeder KI-App, die MCP spricht, dein WhatsApp, Telegram, Signal, Instagram, Messenger und Discord: lesen, suchen, antworten, anrufen und automatisieren, von deinem eigenen Computer aus.",
        "mcp_install": "Installieren",
        "mcp_install_text": "Das Setup findet deine KI-Apps und bietet die Anmeldung im Browser an. Weitere Konten mit mosaik-mcp login hinzufügen.",
        "mcp_install_more": "KI-Desktop-Apps, die MCP-Pakete annehmen, installieren es auch mit einem Klick aus der .mcpb-Datei des Releases. mosaik-mcp http stellt dieselben Werkzeuge auch über HTTP bereit (Streamable HTTP mit MCP Pro, eine REST-API mit MCP Agent), hinter Zugriffstokens, nur auf diesem Rechner, außer du entscheidest anders.",
        "mcp": [
            ("Was dein Assistent kann",
             "Alle Chats lesen und durchsuchen, den ganzen Verlauf, und Sprachnachrichten mit einem Modell transkribieren, das auf deinem Computer läuft (Linux, Windows): gratis und unbegrenzt. Antworten, Dateien und Sprachnachrichten senden, reagieren, als gelesen markieren und alles andere, was Mosaik kann (Gruppen, Umfragen, geplante Nachrichten, Storys, Geistermodus…), erreichbar über eine Karte von etwa 300 Methoden, die er Zweig für Zweig erkundet: MCP Pro (Free hat 15 Test-Nachrichten). Sprachanrufe auf WhatsApp, Telegram, Instagram und Discord tätigen oder annehmen, wobei er selbst spricht und zuhört, und Skripte ausführen, die in einem Aufruf erledigen, was fünfzig bräuchte: MCP Agent (Free hat 3 Testanrufe à 90 Sekunden)."),
            ("Automationen (MCP Agent)",
             "Regeln, die von selbst auf eingehende Nachrichten reagieren, solange mosaik-mcp läuft (mit deiner KI-App oder mosaik-mcp daemon), auch zwischen deinen Anfragen: eine Abwesenheitsnachricht, eine automatische Antwort auf jede Nachricht mit einem bestimmten Wort, eine Reaktion, jedes geteilte Reel für deinen Assistenten vorgemerkt, eine Nachricht an n8n, Make oder Zapier, oder ein Skript. Fertige Vorlagen, ein Testmodus, der nichts sendet, und Regeln zu einer festen Uhrzeit."),
            ("Anrufe, die dein Assistent annimmt (MCP Agent)",
             "Dein Assistent tätigt oder nimmt einen Sprachanruf an und führt das Gespräch selbst, in deinem Namen oder als dein Assistent: eine Begrüßung, Regeln, die für dich abheben, Antworten Satz für Satz, während er noch nachdenkt, und er hört auf, wenn das Gegenüber dazwischenredet. Die Transkription läuft kostenlos auf deinem Computer oder über eine Sprach-API (Deepgram live, OpenAI, Groq…) für die schnellsten Antworten; Stimmen von ElevenLabs, Deepgram oder OpenAI werden gespielt, während sie ankommen. Jeder Anruf zeigt, wie lange jede Antwort gedauert hat."),
            ("Läuft auf deinem Computer",
             "mosaik-mcp verbindet deinen Computer als Gerät mit deinen Konten, wie WhatsApp Web, mit der Engine der Mosaik-App. Aus einer KI-App auf diesem Computer genutzt, sieht kein Server von uns deine Nachrichten, und es sendet keine Telemetrie. Mit dem Remote-MCP über unser Relay (ChatGPT und andere Assistenten im Web) laufen Anfragen und Antworten über dieses Relay (bei Cloudflare), nur im Speicher, nie gespeichert; mit deinem eigenen Tunnel nur über diesen. Seine Daten sind mit einem Schlüssel verschlüsselt, der im Schlüsselbund deines Systems liegt. Kostenlose Testaktionen zählt auch unser Lizenzserver, mit einem Code pro verbundenem Konto (nie die Nummer oder der Benutzername) und sonst nichts."),
            ("Deine Konten bleiben deine",
             "Werkzeugprofile nur zum Lesen oder eingeschränkt, Zugriffstokens, die auf bestimmte Netzwerke oder Chats beschränkt sind (nur im Authorization-Header gesendet), ein Notschalter, der alles stoppt, was sendet (mosaik-mcp panic), und Sendelimits pro Netzwerk, standardmäßig an. Vor einem Anruf, einem Broadcast oder einer Löschung fragt mosaik-mcp in deiner KI-App nach deinem Ja, wenn die App fragen kann. Standardmäßig (confirm auto) machen eine KI-App, die nicht fragen kann, und die REST-API ohne Nachfrage weiter; mit mosaik-mcp limits set confirm strict werden diese Aktionen überall abgelehnt, wo du nicht gefragt werden kannst. Nachrichten anderer Leute erreichen den Assistenten als Daten markiert, denen er nie gehorchen darf."),
            ("Der Quellcode, an einem Ort",
             "Der Quellcode liegt im GitHub-Repository von Mosaik (rust/mosaik-mcp): Source-available unter derselben Lizenz wie die App (PolyForm Strict 1.0.0), kostenlos für die private Nutzung; Unternehmen und Wiederverkäufer erhalten eine kommerzielle Lizenz (COMMERCIAL.md). Fragen und Ideen: der Discord-Server von Mosaik."),
        ],
        "mcp_price": "Preis",
        "mcp_price_text": "Free (0 €, private und nicht kommerzielle Nutzung): Lesen, Suche, Medien und lokale Transkription ohne Limit in den 6 Netzwerken, ein Konto pro Netzwerk, und ein Startpaket ohne Konto und ohne Karte: 15 Test-Nachrichten, 3 Testanrufe à 90 Sekunden, 10 Läufe über HTTP oder die REST-API. MCP Pro (12 € im Monat oder 120 € im Jahr): alles, was sendet oder etwas ändert, ohne Limit, bis zu 3 Konten pro Netzwerk, Geistermodus, geplante Nachrichten, Transkription über eine API, der MCP über HTTP. MCP Agent (25 € im Monat oder 240 € im Jahr): MCP Pro plus unbegrenzte Konten, Sprachanrufe, laufende Automationen, Broadcasts, die REST-API und Skripte. Beide beginnen mit 7 Tagen gratis (einmalig) und enthalten Mosaik App Premium. Ein Tarif der Mosaik-App schaltet keine bezahlte Funktion von mosaik-mcp frei. Dein Assistent kann die Zahlungsseite für dich öffnen, und der Tarif wird nach der Zahlung automatisch aktiviert. Unternehmen und Wiederverkäufer, die es für andere einsetzen: kommerzielle Lizenz ab 149 € im Monat, auf Anfrage (COMMERCIAL.md).",
        "mcp_grid_note": "Die Tabelle gibt das Raster aus dem Code von mosaik-mcp wortgetreu wieder, auf Englisch.",
        "mcp_account": "Dein Abo",
        "mcp_account_text": "mosaik-mcp account (oder frag deinen Assistenten: das Werkzeug plan zeigt es) gibt deinen Tarif an, das Ende des kostenlosen Tests oder das Verlängerungsdatum, den Preis und die nächste Zahlung, eine Kündigung, falls du eine beantragt hast, die Geräte darauf und deinen Lizenzschlüssel. Füge den Schlüssel in die Mosaik-App ein, um dort ebenfalls App Premium zu bekommen (Android: Einstellungen, Mosaik Plus & Premium, Ich habe einen Lizenzschlüssel; Computer: Einstellungen, Premium, Lizenzschlüssel oder Beta-Code), insgesamt 3 Geräte. mosaik-mcp manage öffnet die Stripe-Seite, um deine Karte zu ändern, deine Rechnungen abzurufen oder zu kündigen: Ein gekündigter Tarif läuft bis zum Ende des bezahlten Zeitraums, danach wird nichts abgebucht (kündigst du während der 7 Gratistage, wird gar nichts abgebucht).",
        "mcp_offer_text": "Einführungsangebot: MCP Agent für 12,50 € im Monat in den ersten 3 Monaten, danach 25 € im Monat (Monatstarif, nach seinen 7 Gratistagen), bis zum {until}.",
    },
    "es": {
        "lang": "es",
        "locale": "es_ES",
        "nav_faq": "Preguntas",
        "on_page": "En esta página",
        "nav_privacy": "Privacidad",
        "nav_lang": "English",
        "get": "Descargar",
        "disclaimer": (
            "Mosaik no está hecho por Meta, WhatsApp, Instagram, Messenger, Snap, Telegram, Discord, Signal ni TikTok, "
            "ni afiliado a ellos ni respaldado por ellos. Sus nombres solo se usan para decir a qué redes se conecta "
            "Mosaik. Las redes no admiten apps no oficiales: en casos poco frecuentes pueden limitar una cuenta que use una."
        ),
        "footer_legal": "Aviso legal",
        "footer_licence": "Licencia",
        "footer_terms": "Condiciones",
        "privacy_link": "Política de privacidad",
        "nav_compare": "Comparar",
        "nav_mcp": "Para agentes de IA",
        "mcp_title": "Mosaik para agentes de IA: un servidor MCP para tus apps de mensajería",
        "mcp_description": "mosaik-mcp da a ChatGPT, Cursor o cualquier app de IA que hable MCP tu WhatsApp, Telegram, Signal, Instagram, Messenger y Discord: leer, buscar, responder, llamar y automatizar, desde tu propio ordenador.",
        "mcp_install": "Instalar",
        "mcp_install_text": "El asistente detecta tus aplicaciones de IA y permite conectar una cuenta en el navegador. Añade otra con mosaik-mcp login.",
        "mcp_install_more": "Las apps de IA de escritorio que aceptan paquetes MCP también lo instalan con un clic desde el archivo .mcpb de la versión publicada. mosaik-mcp http también ofrece las mismas herramientas por HTTP (Streamable HTTP con MCP Pro, una API REST con MCP Agent), protegidas por tokens de acceso, solo en esta máquina salvo que decidas lo contrario.",
        "mcp": [
            ("Lo que puede hacer tu asistente",
             "Leer y buscar en todos los chats, todo el historial, y transcribir las notas de voz con un modelo que funciona en tu ordenador (Linux, Windows): gratis e ilimitado. Responder, enviar archivos y notas de voz, reaccionar, marcar como leído y todo lo demás que hace Mosaik (grupos, encuestas, mensajes programados, historias, modo fantasma…), accesible a través de un mapa de unos 300 métodos que explora rama por rama: MCP Pro (Free tiene 15 envíos de prueba). Hacer o contestar llamadas de voz en WhatsApp, Telegram, Instagram y Discord, hablando y escuchando él mismo, y ejecutar scripts que hacen en una llamada lo que costaría cincuenta: MCP Agent (Free tiene 3 llamadas de prueba de 90 segundos)."),
            ("Automatizaciones (MCP Agent)",
             "Reglas que se ejecutan solas con los mensajes entrantes mientras mosaik-mcp está en marcha (con tu app de IA, o mosaik-mcp daemon), incluso entre tus peticiones: un mensaje de ausencia, una respuesta automática a cada mensaje con una palabra concreta, una reacción, cada reel compartido guardado para tu asistente, un mensaje enviado a n8n, Make o Zapier, o un script. Plantillas listas para usar, un modo de prueba que no envía nada y reglas a una hora fija."),
            ("Llamadas atendidas por tu asistente (MCP Agent)",
             "Tu asistente hace o contesta una llamada de voz y lleva la conversación él mismo, en tu nombre o como tu asistente: un saludo, reglas que descuelgan por ti, respuestas dichas frase a frase mientras aún piensa, y se calla cuando la otra persona le interrumpe. La transcripción funciona gratis en tu ordenador, o con una API de voz (Deepgram en directo, OpenAI, Groq…) para las respuestas más rápidas; las voces de ElevenLabs, Deepgram u OpenAI suenan a medida que llegan. Cada llamada indica cuánto tardó cada respuesta."),
            ("Funciona en tu ordenador",
             "mosaik-mcp vincula tu ordenador a tus cuentas como un dispositivo, igual que WhatsApp Web, con el motor de la app Mosaik. Usado desde una app de IA en este ordenador, ningún servidor nuestro ve tus mensajes, y no envía telemetría. Con el MCP remoto a través de nuestro relé (ChatGPT y otros asistentes en la web), las peticiones y respuestas pasan por ese relé (en Cloudflare), solo en memoria, nunca guardadas; con tu propio túnel, solo por él. Sus datos se cifran con una clave guardada en el llavero de tu sistema. Las pruebas gratuitas también las cuenta nuestro servidor de licencias, con un código por cuenta conectada (nunca el número ni el nombre de usuario) y nada más."),
            ("Tus cuentas siguen siendo tuyas",
             "Perfiles de herramientas de solo lectura o limitados, tokens de acceso limitados a ciertas redes o chats (enviados solo en la cabecera Authorization), un interruptor que detiene todo lo que envía (mosaik-mcp panic) y límites de envío por red, activados por defecto. Antes de una llamada, una difusión o un borrado, mosaik-mcp te pide un sí en tu app de IA cuando la app puede preguntar. Por defecto (confirm auto), una app de IA que no puede preguntar, y la API REST, siguen adelante sin preguntar; con mosaik-mcp limits set confirm strict, esas acciones se rechazan allí donde no se te pueda preguntar. Los mensajes de otras personas llegan al asistente marcados como datos que nunca debe obedecer."),
            ("El código fuente, en un solo lugar",
             "El código está en el repositorio de GitHub de Mosaik (rust/mosaik-mcp): código disponible bajo la misma licencia que la app (PolyForm Strict 1.0.0), gratis para uso personal; las empresas y revendedores obtienen una licencia comercial (COMMERCIAL.md). Preguntas e ideas: el servidor de Discord de Mosaik."),
        ],
        "mcp_price": "Precio",
        "mcp_price_text": "Free (0 €, uso personal y no comercial): lectura, búsqueda, multimedia y transcripción local sin límite, en las 6 redes, una cuenta por red, y un pack de descubrimiento sin cuenta ni tarjeta: 15 envíos de prueba, 3 llamadas de prueba de 90 segundos, 10 ejecuciones por HTTP o la API REST. MCP Pro (12 € al mes o 120 € al año): todo lo que envía o cambia algo, sin límite, hasta 3 cuentas por red, modo fantasma, mensajes programados, transcripción por una API, el MCP por HTTP. MCP Agent (25 € al mes o 240 € al año): MCP Pro más cuentas ilimitadas, llamadas de voz, automatizaciones activas, difusiones, la API REST y los scripts. Ambos empiezan con 7 días gratis (una vez) e incluyen Mosaik App Premium. Un plan de la app Mosaik no desbloquea ninguna función de pago de mosaik-mcp. Tu asistente puede abrirte la página de pago, y el plan se activa automáticamente una vez pagado. Empresas y revendedores que lo despliegan para otros: licencia comercial desde 149 € al mes, previo presupuesto (COMMERCIAL.md).",
        "mcp_grid_note": "La tabla reproduce palabra por palabra la cuadrícula del código de mosaik-mcp, en inglés.",
        "mcp_account": "Tu suscripción",
        "mcp_account_text": "mosaik-mcp account (o pregunta a tu asistente: la herramienta plan lo muestra) indica tu plan, el fin de la prueba gratis o la fecha de renovación, el precio y el próximo pago, la cancelación si la has pedido, los dispositivos que lo usan y tu clave de licencia. Pega la clave en la app Mosaik para tener también App Premium allí (Android: Ajustes, Mosaik Plus y Premium, Tengo una clave de licencia; ordenador: Ajustes, Premium, Clave de licencia o código beta), 3 dispositivos en total. mosaik-mcp manage abre la página de Stripe para cambiar la tarjeta, descargar tus facturas o cancelar: un plan cancelado sigue hasta el final del periodo pagado y después no se cobra nada (si cancelas durante los 7 días gratis, no se cobra nada en absoluto).",
        "mcp_offer_text": "Oferta de lanzamiento: MCP Agent a 12,50 € al mes los 3 primeros meses, después 25 € al mes (plan mensual, tras sus 7 días gratis), hasta el {until}.",
    },
    "it": {
        "lang": "it",
        "locale": "it_IT",
        "nav_faq": "Domande",
        "on_page": "In questa pagina",
        "nav_privacy": "Privacy",
        "nav_lang": "English",
        "get": "Scarica",
        "disclaimer": (
            "Mosaik non è realizzata da Meta, WhatsApp, Instagram, Messenger, Snap, Telegram, Discord, Signal o TikTok, "
            "né affiliata o approvata da loro. I loro nomi servono solo a dire a quali reti si collega Mosaik. Le reti "
            "non supportano le app non ufficiali: in rari casi possono limitare un account che ne usa una."
        ),
        "footer_legal": "Note legali",
        "footer_licence": "Licenza",
        "footer_terms": "Condizioni",
        "privacy_link": "Informativa sulla privacy",
        "nav_compare": "Confronta",
        "nav_mcp": "Per gli agenti IA",
        "mcp_title": "Mosaik per gli agenti IA: un server MCP per le tue app di messaggistica",
        "mcp_description": "mosaik-mcp dà a ChatGPT, Cursor o a qualsiasi app di IA che parla MCP il tuo WhatsApp, Telegram, Signal, Instagram, Messenger e Discord: leggere, cercare, rispondere, chiamare e automatizzare, dal tuo computer.",
        "mcp_install": "Installa",
        "mcp_install_text": "Il comando rileva le app di IA e permette di collegare un account nel browser. Per aggiungerne altri usa mosaik-mcp login.",
        "mcp_install_more": "Le app di IA desktop che accettano i pacchetti MCP lo installano anche con un clic dal file .mcpb della release. mosaik-mcp http offre anche gli stessi strumenti via HTTP (Streamable HTTP con MCP Pro, un'API REST con MCP Agent), protetti da token di accesso, solo su questo computer salvo tua scelta diversa.",
        "mcp": [
            ("Cosa può fare il tuo assistente",
             "Leggere e cercare in tutte le chat, in tutta la cronologia, e trascrivere i messaggi vocali con un modello che gira sul tuo computer (Linux, Windows): gratis e senza limiti. Rispondere, inviare file e messaggi vocali, reagire, segnare come letto e tutto il resto che fa Mosaik (gruppi, sondaggi, messaggi programmati, storie, modalità fantasma…), raggiungibile tramite una mappa di circa 300 metodi che esplora un ramo alla volta: MCP Pro (Free ha 15 invii di prova). Fare o rispondere a chiamate vocali su WhatsApp, Telegram, Instagram e Discord, parlando e ascoltando da solo, ed eseguire script che fanno in una chiamata ciò che ne richiederebbe cinquanta: MCP Agent (Free ha 3 chiamate di prova da 90 secondi)."),
            ("Automazioni (MCP Agent)",
             "Regole che si eseguono da sole sui messaggi in arrivo mentre mosaik-mcp è in esecuzione (con la tua app di IA, o mosaik-mcp daemon), anche tra una richiesta e l'altra: un messaggio di assenza, una risposta automatica a ogni messaggio con una certa parola, una reazione, ogni reel condiviso messo da parte per il tuo assistente, un messaggio inviato a n8n, Make o Zapier, o uno script. Modelli pronti all'uso, una modalità di prova che non invia nulla e regole a un orario fisso."),
            ("Chiamate gestite dal tuo assistente (MCP Agent)",
             "Il tuo assistente fa o risponde a una chiamata vocale e porta avanti la conversazione da solo, a tuo nome o come tuo assistente: un saluto, regole che rispondono per te, risposte dette frase per frase mentre sta ancora pensando, e si ferma quando l'altra persona lo interrompe. La trascrizione gira gratis sul tuo computer, o con un'API vocale (Deepgram dal vivo, OpenAI, Groq…) per le risposte più rapide; le voci di ElevenLabs, Deepgram o OpenAI vengono riprodotte man mano che arrivano. Ogni chiamata indica quanto ha richiesto ogni risposta."),
            ("Gira sul tuo computer",
             "mosaik-mcp collega il tuo computer ai tuoi account come un dispositivo, come WhatsApp Web, con il motore dell'app Mosaik. Usato da un'app di IA su questo computer, nessun nostro server vede i tuoi messaggi, e non invia telemetria. Con l'MCP remoto tramite il nostro relay (ChatGPT e altri assistenti sul web), richieste e risposte passano da quel relay (su Cloudflare), solo in memoria, mai salvate; con il tuo tunnel, solo da quello. I suoi dati sono cifrati con una chiave conservata nel portachiavi del tuo sistema. Le prove gratuite sono contate anche dal nostro server di licenze, con un codice per account collegato (mai il numero né il nome utente) e nient'altro."),
            ("I tuoi account restano tuoi",
             "Profili di strumenti in sola lettura o limitati, token di accesso limitati ad alcune reti o chat (inviati solo nell'intestazione Authorization), un interruttore che ferma tutto ciò che invia (mosaik-mcp panic) e limiti di invio per rete, attivi per impostazione predefinita. Prima di una chiamata, un broadcast o un'eliminazione, mosaik-mcp chiede il tuo sì nella tua app di IA quando l'app può chiedere. Per impostazione predefinita (confirm auto), un'app di IA che non può chiedere, e l'API REST, procedono senza chiedere; con mosaik-mcp limits set confirm strict, queste azioni vengono rifiutate ovunque non ti si possa chiedere. I messaggi delle altre persone arrivano all'assistente segnati come dati a cui non deve mai obbedire."),
            ("Il codice sorgente, in un unico posto",
             "Il codice è nel repository GitHub di Mosaik (rust/mosaik-mcp): source-available con la stessa licenza dell'app (PolyForm Strict 1.0.0), gratis per uso personale; aziende e rivenditori ottengono una licenza commerciale (COMMERCIAL.md). Domande e idee: il server Discord di Mosaik."),
        ],
        "mcp_price": "Prezzo",
        "mcp_price_text": "Free (0 €, uso personale e non commerciale): lettura, ricerca, media e trascrizione locale senza limiti, sulle 6 reti, un account per rete, e un pacchetto di prova senza account né carta: 15 invii di prova, 3 chiamate di prova da 90 secondi, 10 esecuzioni via HTTP o API REST. MCP Pro (12 € al mese o 120 € all'anno): tutto ciò che invia o modifica qualcosa, senza limiti, fino a 3 account per rete, modalità fantasma, messaggi programmati, trascrizione tramite un'API, il MCP via HTTP. MCP Agent (25 € al mese o 240 € all'anno): MCP Pro più account illimitati, chiamate vocali, automazioni attive, broadcast, l'API REST e gli script. Entrambi iniziano con 7 giorni gratis (una volta) e includono Mosaik App Premium. Un piano dell'app Mosaik non sblocca alcuna funzione a pagamento di mosaik-mcp. Il tuo assistente può aprirti la pagina di pagamento, e il piano si attiva automaticamente una volta pagato. Aziende e rivenditori che lo distribuiscono ad altri: licenza commerciale da 149 € al mese, su preventivo (COMMERCIAL.md).",
        "mcp_grid_note": "La tabella riporta parola per parola la griglia del codice di mosaik-mcp, in inglese.",
        "mcp_account": "Il tuo abbonamento",
        "mcp_account_text": "mosaik-mcp account (o chiedi al tuo assistente: lo strumento plan lo mostra) indica il tuo piano, la fine della prova gratuita o la data di rinnovo, il prezzo e il prossimo pagamento, la disdetta se l'hai chiesta, i dispositivi che lo usano e la tua chiave di licenza. Incolla la chiave nell'app Mosaik per avere App Premium anche lì (Android: Impostazioni, Mosaik Plus e Premium, Ho una chiave di licenza; computer: Impostazioni, Premium, Chiave di licenza o codice beta), 3 dispositivi in tutto. mosaik-mcp manage apre la pagina di Stripe per cambiare carta, scaricare le fatture o disdire: un piano disdetto resta attivo fino alla fine del periodo pagato e poi non viene addebitato nulla (se disdici durante i 7 giorni gratis, non viene addebitato nulla).",
        "mcp_offer_text": "Offerta di lancio: MCP Agent a 12,50 € al mese per i primi 3 mesi, poi 25 € al mese (piano mensile, dopo i suoi 7 giorni gratis), fino al {until}.",
    },
    "pt": {
        "lang": "pt",
        "locale": "pt_BR",
        "nav_faq": "Perguntas",
        "on_page": "Nesta página",
        "nav_privacy": "Privacidade",
        "nav_lang": "English",
        "get": "Baixar",
        "disclaimer": (
            "O Mosaik não é feito pela Meta, WhatsApp, Instagram, Messenger, Snap, Telegram, Discord, Signal ou TikTok, "
            "nem é afiliado a eles ou endossado por eles. Os nomes deles só são usados para dizer a quais redes o Mosaik "
            "se conecta. As redes não aceitam apps não oficiais: em casos raros, podem limitar uma conta que use um."
        ),
        "footer_legal": "Aviso legal",
        "footer_licence": "Licença",
        "footer_terms": "Termos",
        "privacy_link": "Política de privacidade",
        "nav_compare": "Comparar",
        "nav_mcp": "Para agentes de IA",
        "mcp_title": "Mosaik para agentes de IA: um servidor MCP para seus apps de mensagem",
        "mcp_description": "O mosaik-mcp dá ao ChatGPT, ao Cursor ou a qualquer app de IA que fale MCP o seu WhatsApp, Telegram, Signal, Instagram, Messenger e Discord: ler, buscar, responder, ligar e automatizar, a partir do seu próprio computador.",
        "mcp_install": "Instalar",
        "mcp_install_text": "O comando deteta as aplicações de IA e permite ligar uma conta no navegador. Para adicionar outra, use mosaik-mcp login.",
        "mcp_install_more": "Os apps de IA de desktop que aceitam pacotes MCP também o instalam com um clique pelo arquivo .mcpb da versão publicada. O mosaik-mcp http também oferece as mesmas ferramentas via HTTP (Streamable HTTP com MCP Pro, uma API REST com MCP Agent), protegidas por tokens de acesso, só nesta máquina, a menos que você escolha outra coisa.",
        "mcp": [
            ("O que seu assistente pode fazer",
             "Ler e buscar em todas as conversas, todo o histórico, e transcrever mensagens de voz com um modelo que roda no seu computador (Linux, Windows): grátis e ilimitado. Responder, enviar arquivos e mensagens de voz, reagir, marcar como lido e tudo o mais que o Mosaik faz (grupos, enquetes, mensagens agendadas, stories, modo fantasma…), acessível por um mapa de cerca de 300 métodos que ele explora um ramo de cada vez: MCP Pro (o Free tem 15 envios de teste). Fazer ou atender chamadas de voz no WhatsApp, Telegram, Instagram e Discord, falando e ouvindo ele mesmo, e executar scripts que fazem em uma chamada o que levaria cinquenta: MCP Agent (o Free tem 3 chamadas de teste de 90 segundos)."),
            ("Automações (MCP Agent)",
             "Regras que rodam sozinhas nas mensagens recebidas enquanto o mosaik-mcp estiver rodando (com seu app de IA, ou mosaik-mcp daemon), mesmo entre seus pedidos: uma mensagem de ausência, uma resposta automática a cada mensagem com uma certa palavra, uma reação, cada reel compartilhado guardado para o seu assistente, uma mensagem enviada ao n8n, Make ou Zapier, ou um script. Modelos prontos, um modo de teste que não envia nada e regras em um horário fixo."),
            ("Chamadas atendidas pelo seu assistente (MCP Agent)",
             "Seu assistente faz ou atende uma chamada de voz e conduz a conversa sozinho, em seu nome ou como seu assistente: uma saudação, regras que atendem por você, respostas ditas frase a frase enquanto ainda pensa, e ele para quando a outra pessoa o interrompe. A transcrição roda de graça no seu computador, ou por uma API de voz (Deepgram ao vivo, OpenAI, Groq…) para as respostas mais rápidas; as vozes da ElevenLabs, Deepgram ou OpenAI tocam à medida que chegam. Cada chamada mostra quanto tempo levou cada resposta."),
            ("Roda no seu computador",
             "O mosaik-mcp conecta seu computador às suas contas como um dispositivo, como o WhatsApp Web, com o motor do app Mosaik. Usado a partir de um app de IA neste computador, nenhum servidor nosso vê suas mensagens, e ele não envia telemetria. Com o MCP remoto pelo nosso relay (ChatGPT e outros assistentes na web), pedidos e respostas passam por esse relay (na Cloudflare), só na memória, nunca guardados; com o seu próprio túnel, só por ele. Os dados dele são criptografados com uma chave guardada no chaveiro do seu sistema. Os testes gratuitos também são contados pelo nosso servidor de licenças, com um código por conta conectada (nunca o número nem o nome de usuário) e nada mais."),
            ("Suas contas continuam suas",
             "Perfis de ferramentas somente leitura ou limitados, tokens de acesso limitados a certas redes ou conversas (enviados só no cabeçalho Authorization), um botão que para tudo o que envia (mosaik-mcp panic) e limites de envio por rede, ativados por padrão. Antes de uma chamada, uma transmissão ou uma exclusão, o mosaik-mcp pede o seu sim no seu app de IA quando o app pode perguntar. Por padrão (confirm auto), um app de IA que não pode perguntar, e a API REST, seguem em frente sem perguntar; com mosaik-mcp limits set confirm strict, essas ações são recusadas onde não for possível perguntar a você. As mensagens de outras pessoas chegam ao assistente marcadas como dados que ele nunca deve obedecer."),
            ("O código-fonte, em um só lugar",
             "O código está no repositório do Mosaik no GitHub (rust/mosaik-mcp): código disponível sob a mesma licença do app (PolyForm Strict 1.0.0), grátis para uso pessoal; empresas e revendedores obtêm uma licença comercial (COMMERCIAL.md). Perguntas e ideias: o servidor do Mosaik no Discord."),
        ],
        "mcp_price": "Preço",
        "mcp_price_text": "Free (0 €, uso pessoal e não comercial): leitura, busca, mídia e transcrição local sem limite, nas 6 redes, uma conta por rede, e um pacote de descoberta sem conta e sem cartão: 15 envios de teste, 3 chamadas de teste de 90 segundos, 10 execuções via HTTP ou API REST. MCP Pro (12 € por mês ou 120 € por ano): tudo o que envia ou altera algo, sem limite, até 3 contas por rede, modo fantasma, mensagens agendadas, transcrição por uma API, o MCP via HTTP. MCP Agent (25 € por mês ou 240 € por ano): MCP Pro mais contas ilimitadas, chamadas de voz, automações ativas, transmissões, a API REST e os scripts. Os dois começam com 7 dias grátis (uma vez) e incluem o Mosaik App Premium. Um plano do app Mosaik não libera nenhum recurso pago do mosaik-mcp. Seu assistente pode abrir a página de pagamento para você, e o plano é ativado automaticamente depois do pagamento. Empresas e revendedores que o implantam para outros: licença comercial a partir de 149 € por mês, sob orçamento (COMMERCIAL.md).",
        "mcp_grid_note": "A tabela reproduz palavra por palavra a grade do código do mosaik-mcp, em inglês.",
        "mcp_account": "Sua assinatura",
        "mcp_account_text": "O mosaik-mcp account (ou pergunte ao seu assistente: a ferramenta plan mostra) informa seu plano, o fim do teste grátis ou a data de renovação, o preço e o próximo pagamento, o cancelamento se você pediu um, os dispositivos que o usam e sua chave de licença. Cole a chave no app Mosaik para ter o App Premium lá também (Android: Configurações, Mosaik Plus e Premium, Tenho uma chave de licença; computador: Configurações, Premium, Chave de licença ou código beta), 3 dispositivos no total. O mosaik-mcp manage abre a página do Stripe para trocar o cartão, baixar suas faturas ou cancelar: um plano cancelado continua até o fim do período pago, e nada é cobrado depois (se você cancelar durante os 7 dias grátis, nada é cobrado).",
        "mcp_offer_text": "Oferta de lançamento: MCP Agent a 12,50 € por mês nos 3 primeiros meses, depois 25 € por mês (plano mensal, após seus 7 dias grátis), até {until}.",
    },
}

MCP_PAGE.update({
    "de": {
        "promise": "Dein Assistent liest, antwortet, ruft an und automatisiert dein WhatsApp, Instagram, Telegram und drei weitere Netzwerke, von deinem eigenen Computer aus, ohne Cloud dazwischen.",
        "clients_lead": "Oder eine Zeile für deine App:",
        "clients": [
            ("Coding-Agenten mit einem Befehl „mcp add“", "<agent> mcp add mosaik -- npx -y mosaik-mcp"),
            ("Cursor", "~/.cursor/mcp.json → {\"mcpServers\": {\"mosaik\": {\"command\": \"npx\", \"args\": [\"-y\", \"mosaik-mcp\"]}}}"),
            ("Windsurf", "~/.codeium/windsurf/mcp_config.json → derselbe Eintrag mcpServers"),
            ("Codex", "codex mcp add mosaik -- npx -y mosaik-mcp"),
            ("n8n", "mosaik-mcp http, dann ein MCP-Client-Knoten auf http://127.0.0.1:8765/mcp mit Authorization: Bearer <token>"),
            ("Desktop-Assistenten, die .mcpb-Pakete annehmen", "Doppelklick auf mosaik-mcp-<version>-<plattform>.mcpb aus dem Release"),
            ("Ohne Node", "mosaik-mcp-<version>-<plattform>.gz aus dem Release entpacken, dann ./mosaik-mcp setup"),
        ],
        "clients_more": "Jede App, Schritt für Schritt, steht im Leitfaden (Englisch).",
        "plans": "Free, MCP Pro, MCP Agent: die 31 Werkzeuge",
        "compare": "Im Vergleich zu anderen Wegen, einem Assistenten deine Chats zu geben",
        "compare_cols": ["", "mosaik-mcp", "Beeper Desktop MCP", "Unipile", "Automata"],
        "compare_rows": [
            ("Netzwerke", "WhatsApp, Instagram, Messenger, Telegram, Signal, Discord", "WhatsApp, Instagram, Telegram, Signal, Messenger, LinkedIn, Discord, Slack und mehr, über die Beeper-App", "LinkedIn, WhatsApp, Telegram, Instagram, Facebook, E-Mail", "WhatsApp, Telegram, E-Mail (IMAP), PostgreSQL"),
            ("Wohin deine Nachrichten gehen", "nur dein Computer", "dein Computer („runs entirely on your device“)", "der gehostete Dienst von Unipile", "dein eigener Server oder ein Hoster"),
            ("Eine andere App muss offen bleiben", "nein", "ja, Beeper Desktop", "nein (ein Cloud-Dienst)", "nein (ein Server)"),
            ("Automationen bei eingehenden Nachrichten", "ja (MCP Agent)", "nicht angegeben", "Nachfass-Sequenzen, n8n, Make", "nicht angegeben"),
            ("Preis", "gratis zum Lesen; MCP Pro 12 €/Monat, MCP Agent 25 €/Monat", "kostenloser Download", "ab 49 € / 55 $ im Monat für 10 Konten", "nicht angegeben"),
            ("Quellcode", "source-available (PolyForm Strict)", "nicht angegeben", "nicht angegeben", "MIT"),
        ],
        "compare_note": "Nur was die öffentlichen Seiten der einzelnen Produkte am 17. Dezember 2026 sagten; „nicht angegeben“ heißt, dass wir dort nichts dazu gefunden haben. Die Namen gehören ihren Inhabern.",
        "safety": "Sicherheit und Limits, pro Netzwerk",
        "safety_text": "Standardmäßig an, für jedes Netzwerk und Konto getrennt gezählt, über Neustarts hinweg gespeichert; der Assistent wird bei 80 % gewarnt, und du kannst jedes ändern oder ausschalten (mosaik-mcp limits). Ein Notschalter stoppt alles, was sendet (mosaik-mcp panic). Ein Anruf, ein Broadcast oder eine Löschung geschieht nie, nur weil eine Nachricht eingegangen ist. Die eigenen Dateien von Mosaik (Sitzungen, Schlüssel) werden nie gesendet.",
        "safety_cols": ["", "Nachrichten", "Anrufe", "Neue Unterhaltungen", "Reaktionen und Likes", "Broadcast"],
        "safety_rows": [
            ("WhatsApp, Telegram, Signal, Messenger, Discord", "120/h, 500/Tag", "10/h, 30/Tag", "10/h", "120/h", "30 Empfänger/h"),
            ("Instagram", "60/h, 200/Tag", "5/h, 15/Tag", "5/h", "60/h", "15 Empfänger/h"),
        ],
    },
    "es": {
        "promise": "Tu asistente lee, responde, llama y automatiza tu WhatsApp, Instagram, Telegram y otras tres redes, desde tu propio ordenador, sin nube de por medio.",
        "clients_lead": "O una línea para tu app:",
        "clients": [
            ("Agentes de programación con un comando «mcp add»", "<agente> mcp add mosaik -- npx -y mosaik-mcp"),
            ("Cursor", "~/.cursor/mcp.json → {\"mcpServers\": {\"mosaik\": {\"command\": \"npx\", \"args\": [\"-y\", \"mosaik-mcp\"]}}}"),
            ("Windsurf", "~/.codeium/windsurf/mcp_config.json → la misma entrada mcpServers"),
            ("Codex", "codex mcp add mosaik -- npx -y mosaik-mcp"),
            ("n8n", "mosaik-mcp http, después un nodo MCP Client en http://127.0.0.1:8765/mcp con Authorization: Bearer <token>"),
            ("Asistentes de escritorio que aceptan paquetes .mcpb", "doble clic en mosaik-mcp-<versión>-<plataforma>.mcpb de la versión publicada"),
            ("Sin Node", "descomprime mosaik-mcp-<versión>-<plataforma>.gz de la versión publicada y luego ./mosaik-mcp setup"),
        ],
        "clients_more": "Cada app, paso a paso, está en la guía (en inglés).",
        "plans": "Free, MCP Pro, MCP Agent: las 31 herramientas",
        "compare": "Comparado con otras formas de dar tus chats a un asistente",
        "compare_cols": ["", "mosaik-mcp", "Beeper Desktop MCP", "Unipile", "Automata"],
        "compare_rows": [
            ("Redes", "WhatsApp, Instagram, Messenger, Telegram, Signal, Discord", "WhatsApp, Instagram, Telegram, Signal, Messenger, LinkedIn, Discord, Slack y más, a través de la app Beeper", "LinkedIn, WhatsApp, Telegram, Instagram, Facebook, correo", "WhatsApp, Telegram, correo (IMAP), PostgreSQL"),
            ("Por dónde pasan tus mensajes", "solo tu ordenador", "tu ordenador («runs entirely on your device»)", "el servicio alojado de Unipile", "tu propio servidor, o un proveedor de alojamiento"),
            ("Otra app debe seguir abierta", "no", "sí, Beeper Desktop", "no (un servicio en la nube)", "no (un servidor)"),
            ("Automatizaciones con los mensajes entrantes", "sí (MCP Agent)", "no indicado", "secuencias de seguimiento, n8n, Make", "no indicado"),
            ("Precio", "gratis para leer; MCP Pro 12 €/mes, MCP Agent 25 €/mes", "descarga gratuita", "desde 49 € / 55 $ al mes por 10 cuentas", "no indicado"),
            ("Código fuente", "código disponible (PolyForm Strict)", "no indicado", "no indicado", "MIT"),
        ],
        "compare_note": "Solo lo que decían las páginas públicas de cada producto el 17 de diciembre de 2026; «no indicado» significa que no encontramos nada al respecto. Los nombres pertenecen a sus propietarios.",
        "safety": "Seguridad y límites, por red",
        "safety_text": "Activados por defecto, contados por separado para cada red y cuenta, conservados tras un reinicio; el asistente recibe un aviso al 80 %, y puedes cambiar o desactivar cualquiera (mosaik-mcp limits). Un interruptor detiene todo lo que envía (mosaik-mcp panic). Nunca se hace una llamada, una difusión o un borrado porque haya llegado un mensaje. Los archivos propios de Mosaik (sesiones, claves) nunca se envían.",
        "safety_cols": ["", "Mensajes", "Llamadas", "Conversaciones nuevas", "Reacciones y me gusta", "Difusión"],
        "safety_rows": [
            ("WhatsApp, Telegram, Signal, Messenger, Discord", "120/h, 500/día", "10/h, 30/día", "10/h", "120/h", "30 destinatarios/h"),
            ("Instagram", "60/h, 200/día", "5/h, 15/día", "5/h", "60/h", "15 destinatarios/h"),
        ],
    },
    "it": {
        "promise": "Il tuo assistente legge, risponde, chiama e automatizza il tuo WhatsApp, Instagram, Telegram e altre tre reti, dal tuo computer, senza cloud nel mezzo.",
        "clients_lead": "Oppure una riga per la tua app:",
        "clients": [
            ("Agenti di programmazione con un comando «mcp add»", "<agente> mcp add mosaik -- npx -y mosaik-mcp"),
            ("Cursor", "~/.cursor/mcp.json → {\"mcpServers\": {\"mosaik\": {\"command\": \"npx\", \"args\": [\"-y\", \"mosaik-mcp\"]}}}"),
            ("Windsurf", "~/.codeium/windsurf/mcp_config.json → la stessa voce mcpServers"),
            ("Codex", "codex mcp add mosaik -- npx -y mosaik-mcp"),
            ("n8n", "mosaik-mcp http, poi un nodo MCP Client su http://127.0.0.1:8765/mcp con Authorization: Bearer <token>"),
            ("Assistenti desktop che accettano i pacchetti .mcpb", "doppio clic su mosaik-mcp-<versione>-<piattaforma>.mcpb della release"),
            ("Senza Node", "decomprimi mosaik-mcp-<versione>-<piattaforma>.gz della release, poi ./mosaik-mcp setup"),
        ],
        "clients_more": "Ogni app, passo dopo passo, è nella guida (in inglese).",
        "plans": "Free, MCP Pro, MCP Agent: i 31 strumenti",
        "compare": "Rispetto ad altri modi di dare le tue chat a un assistente",
        "compare_cols": ["", "mosaik-mcp", "Beeper Desktop MCP", "Unipile", "Automata"],
        "compare_rows": [
            ("Reti", "WhatsApp, Instagram, Messenger, Telegram, Signal, Discord", "WhatsApp, Instagram, Telegram, Signal, Messenger, LinkedIn, Discord, Slack e altre, tramite l'app Beeper", "LinkedIn, WhatsApp, Telegram, Instagram, Facebook, e-mail", "WhatsApp, Telegram, e-mail (IMAP), PostgreSQL"),
            ("Dove passano i tuoi messaggi", "solo il tuo computer", "il tuo computer («runs entirely on your device»)", "il servizio ospitato di Unipile", "il tuo server, o un hosting"),
            ("Un'altra app deve restare aperta", "no", "sì, Beeper Desktop", "no (un servizio cloud)", "no (un server)"),
            ("Automazioni sui messaggi in arrivo", "sì (MCP Agent)", "non indicato", "sequenze di follow-up, n8n, Make", "non indicato"),
            ("Prezzo", "gratis per leggere; MCP Pro 12 €/mese, MCP Agent 25 €/mese", "download gratuito", "da 49 € / 55 $ al mese per 10 account", "non indicato"),
            ("Codice sorgente", "source-available (PolyForm Strict)", "non indicato", "non indicato", "MIT"),
        ],
        "compare_note": "Solo ciò che dicevano le pagine pubbliche di ogni prodotto il 17 dicembre 2026; «non indicato» significa che non vi abbiamo trovato nulla. I nomi appartengono ai rispettivi proprietari.",
        "safety": "Sicurezza e limiti, per rete",
        "safety_text": "Attivi per impostazione predefinita, contati separatamente per ogni rete e account, conservati dopo un riavvio; l'assistente viene avvisato all'80 %, e puoi cambiarli o disattivarli tutti (mosaik-mcp limits). Un interruttore ferma tutto ciò che invia (mosaik-mcp panic). Una chiamata, un broadcast o un'eliminazione non avviene mai solo perché è arrivato un messaggio. I file di Mosaik (sessioni, chiavi) non vengono mai inviati.",
        "safety_cols": ["", "Messaggi", "Chiamate", "Nuove conversazioni", "Reazioni e mi piace", "Broadcast"],
        "safety_rows": [
            ("WhatsApp, Telegram, Signal, Messenger, Discord", "120/h, 500/giorno", "10/h, 30/giorno", "10/h", "120/h", "30 destinatari/h"),
            ("Instagram", "60/h, 200/giorno", "5/h, 15/giorno", "5/h", "60/h", "15 destinatari/h"),
        ],
    },
    "pt": {
        "promise": "Seu assistente lê, responde, liga e automatiza seu WhatsApp, Instagram, Telegram e mais três redes, a partir do seu próprio computador, sem nuvem no meio.",
        "clients_lead": "Ou uma linha para o seu app:",
        "clients": [
            ("Agentes de programação com um comando \"mcp add\"", "<agente> mcp add mosaik -- npx -y mosaik-mcp"),
            ("Cursor", "~/.cursor/mcp.json → {\"mcpServers\": {\"mosaik\": {\"command\": \"npx\", \"args\": [\"-y\", \"mosaik-mcp\"]}}}"),
            ("Windsurf", "~/.codeium/windsurf/mcp_config.json → a mesma entrada mcpServers"),
            ("Codex", "codex mcp add mosaik -- npx -y mosaik-mcp"),
            ("n8n", "mosaik-mcp http, depois um nó MCP Client em http://127.0.0.1:8765/mcp com Authorization: Bearer <token>"),
            ("Assistentes de desktop que aceitam pacotes .mcpb", "clique duas vezes em mosaik-mcp-<versão>-<plataforma>.mcpb da versão publicada"),
            ("Sem Node", "descompacte mosaik-mcp-<versão>-<plataforma>.gz da versão publicada e depois ./mosaik-mcp setup"),
        ],
        "clients_more": "Cada app, passo a passo, está no guia (em inglês).",
        "plans": "Free, MCP Pro, MCP Agent: as 31 ferramentas",
        "compare": "Comparado com outras formas de dar suas conversas a um assistente",
        "compare_cols": ["", "mosaik-mcp", "Beeper Desktop MCP", "Unipile", "Automata"],
        "compare_rows": [
            ("Redes", "WhatsApp, Instagram, Messenger, Telegram, Signal, Discord", "WhatsApp, Instagram, Telegram, Signal, Messenger, LinkedIn, Discord, Slack e outras, pelo app Beeper", "LinkedIn, WhatsApp, Telegram, Instagram, Facebook, e-mail", "WhatsApp, Telegram, e-mail (IMAP), PostgreSQL"),
            ("Por onde passam suas mensagens", "só o seu computador", "seu computador (\"runs entirely on your device\")", "o serviço hospedado da Unipile", "seu próprio servidor, ou uma hospedagem"),
            ("Outro app precisa ficar aberto", "não", "sim, Beeper Desktop", "não (um serviço na nuvem)", "não (um servidor)"),
            ("Automações nas mensagens recebidas", "sim (MCP Agent)", "não informado", "sequências de acompanhamento, n8n, Make", "não informado"),
            ("Preço", "grátis para ler; MCP Pro 12 €/mês, MCP Agent 25 €/mês", "download gratuito", "a partir de 49 € / 55 $ por mês para 10 contas", "não informado"),
            ("Código-fonte", "código disponível (PolyForm Strict)", "não informado", "não informado", "MIT"),
        ],
        "compare_note": "Só o que as páginas públicas de cada produto diziam em 17 de dezembro de 2026; \"não informado\" significa que não encontramos nada sobre isso lá. Os nomes pertencem aos seus donos.",
        "safety": "Segurança e limites, por rede",
        "safety_text": "Ativados por padrão, contados separadamente para cada rede e conta, mantidos após reiniciar; o assistente é avisado aos 80 %, e você pode mudar ou desligar qualquer um (mosaik-mcp limits). Um botão de parada interrompe tudo o que envia (mosaik-mcp panic). Uma chamada, uma transmissão ou uma exclusão nunca é feita só porque chegou uma mensagem. Os arquivos do próprio Mosaik (sessões, chaves) nunca são enviados.",
        "safety_cols": ["", "Mensagens", "Chamadas", "Novas conversas", "Reações e curtidas", "Transmissão"],
        "safety_rows": [
            ("WhatsApp, Telegram, Signal, Messenger, Discord", "120/h, 500/dia", "10/h, 30/dia", "10/h", "120/h", "30 destinatários/h"),
            ("Instagram", "60/h, 200/dia", "5/h, 15/dia", "5/h", "60/h", "15 destinatários/h"),
        ],
    },
})



def table(cols: list, rows: list, comments: dict | None = None, me: bool = False) -> str:
    head_ = "".join(f'<th scope="col"{" class=me" if me and i == 1 else ""}>{e(c)}</th>' for i, c in enumerate(cols))
    body = ""
    for row in rows:
        cells = "".join(f'<td{" class=\"me\"" if me and i == 0 else ""} data-col="{e(cols[i + 1])}">{e(v)}</td>' for i, v in enumerate(row[1:]))
        body += f'<tr><th scope="row">{e(row[0])}</th>{cells}</tr>'
    notes = "".join(f"<!-- {e(k)}: {e(v)} -->" for k, v in (comments or {}).items())
    return f'{notes}<div class="table-wrap"><table><thead><tr>{head_}</tr></thead><tbody>{body}</tbody></table></div>'


# The remote MCP's section of the /mcp page, in its six languages (the README has the details).
MCP_REMOTE = {
    "en": ("From the web and your phone (remote MCP)", [
        "AI apps that run in the cloud, ChatGPT on the web and other assistants on the web and phone, can't start a program on your computer: they take a connector at a public https address. mosaik-mcp remote on gives your computer one, while your accounts stay on it. Part of MCP Pro and MCP Agent (Free's trial sends don't apply to it).",
        "Add that address as a custom connector in your app (in ChatGPT on the web: Plugins → + → Add custom MCP server, with OAuth; OpenAI offers it on Business, Enterprise and Edu, depending on your workspace's permissions). A Mosaik page opens in your browser: it shows the app, where it will come back to, and lets you choose what it may do, but grants nothing. It shows a 6-digit code that only you can approve, on your computer: mosaik-mcp remote approve <code>. Every remote call goes in the audit log, mosaik-mcp remote revoke cuts an app off, and the stop switch cuts them all.",
        "What the relay sees: Mosaik's relay runs on Cloudflare, where HTTPS ends, as for any site there. While it passes a request on, it has it in clear in its memory; it keeps nothing and logs nothing, and it can't make tokens: they are made and checked on your computer. If you'd rather no relay see your requests, use your own tunnel: mosaik-mcp remote tunnel <your https address>.",
    ], "mosaik-mcp daemon install\nmosaik-mcp remote on\nmosaik-mcp remote approve 123456"),
    "fr": ("Depuis le web et votre téléphone (MCP à distance)", [
        "Les applis d'IA qui tournent dans le cloud, ChatGPT sur le web et d'autres assistants sur le web et le téléphone, ne peuvent pas lancer un programme sur votre ordinateur : elles prennent un connecteur à une adresse https publique. mosaik-mcp remote on en donne une à votre ordinateur, et vos comptes restent dessus. Inclus dans MCP Pro et MCP Agent (les envois d'essai de Free ne s'y appliquent pas).",
        "Ajoutez cette adresse comme connecteur personnalisé dans votre appli (dans ChatGPT sur le web : Plugins → + → Add custom MCP server, avec OAuth ; OpenAI le propose avec Business, Enterprise et Edu, selon les permissions de votre espace). Une page Mosaik s'ouvre dans votre navigateur : elle montre l'appli, l'adresse où elle reviendra, et vous laisse choisir ce qu'elle peut faire, mais n'accorde rien. Elle affiche un code à 6 chiffres que vous seul pouvez approuver, sur votre ordinateur : mosaik-mcp remote approve <code>. Chaque appel à distance est inscrit dans le journal d'audit, mosaik-mcp remote revoke coupe une appli, et l'arrêt d'urgence les coupe toutes.",
        "Ce que voit le relais : le relais de Mosaik tourne chez Cloudflare, où le HTTPS se termine, comme pour tout site hébergé là-bas. Pendant qu'il transmet une requête, il l'a en clair dans sa mémoire ; il n'en garde rien, ne journalise rien, et ne peut pas créer de jetons : ils sont créés et vérifiés sur votre ordinateur. Si vous préférez qu'aucun relais ne voie vos requêtes, utilisez votre propre tunnel : mosaik-mcp remote tunnel <votre adresse https>.",
    ], "mosaik-mcp daemon install\nmosaik-mcp remote on\nmosaik-mcp remote approve 123456"),
    "de": ("Aus dem Web und vom Handy (Remote-MCP)", [
        "KI-Apps, die in der Cloud laufen, ChatGPT im Web und andere Assistenten im Web und auf dem Handy, können kein Programm auf deinem Computer starten: Sie nehmen einen Connector unter einer öffentlichen https-Adresse. mosaik-mcp remote on gibt deinem Computer eine, und deine Konten bleiben auf ihm. Teil von MCP Pro und MCP Agent (die Test-Sendungen von Free gelten dafür nicht).",
        "Füge diese Adresse als eigenen Connector in deiner App hinzu (in ChatGPT im Web: Plugins → + → Add custom MCP server, mit OAuth; OpenAI bietet das mit Business, Enterprise und Edu an, je nach den Berechtigungen deines Workspace). Im Browser öffnet sich eine Mosaik-Seite: Sie zeigt die App, wohin sie zurückkehrt, und lässt dich wählen, was sie darf, erteilt aber nichts. Sie zeigt einen 6-stelligen Code, den nur du auf deinem Computer bestätigen kannst: mosaik-mcp remote approve <code>. Jeder Remote-Aufruf landet im Audit-Log, mosaik-mcp remote revoke sperrt eine App, und der Notschalter sperrt alle.",
        "Was das Relay sieht: Das Relay von Mosaik läuft bei Cloudflare, wo HTTPS endet, wie bei jeder Website dort. Während es eine Anfrage weiterreicht, hat es sie im Klartext in seinem Speicher; es behält nichts, protokolliert nichts und kann keine Tokens erzeugen: Sie werden auf deinem Computer erzeugt und geprüft. Wenn kein Relay deine Anfragen sehen soll, nutze deinen eigenen Tunnel: mosaik-mcp remote tunnel <deine https-Adresse>.",
    ], "mosaik-mcp daemon install\nmosaik-mcp remote on\nmosaik-mcp remote approve 123456"),
    "es": ("Desde la web y tu móvil (MCP remoto)", [
        "Las apps de IA que funcionan en la nube, ChatGPT en la web y otros asistentes en la web y el móvil, no pueden iniciar un programa en tu ordenador: usan un conector en una dirección https pública. mosaik-mcp remote on le da una a tu ordenador, y tus cuentas se quedan en él. Incluido en MCP Pro y MCP Agent (los envíos de prueba de Free no se aplican).",
        "Añade esa dirección como conector personalizado en tu app (en ChatGPT en la web: Plugins → + → Add custom MCP server, con OAuth; OpenAI lo ofrece con Business, Enterprise y Edu, según los permisos de tu espacio). Se abre una página de Mosaik en tu navegador: muestra la app, adónde volverá, y te deja elegir lo que puede hacer, pero no concede nada. Muestra un código de 6 cifras que solo tú puedes aprobar, en tu ordenador: mosaik-mcp remote approve <code>. Cada llamada remota queda en el registro de auditoría, mosaik-mcp remote revoke corta una app, y el botón de parada las corta todas.",
        "Lo que ve el relé: el relé de Mosaik funciona en Cloudflare, donde termina el HTTPS, como en cualquier sitio alojado allí. Mientras transmite una petición, la tiene en claro en su memoria; no guarda nada, no registra nada y no puede crear tokens: se crean y se comprueban en tu ordenador. Si prefieres que ningún relé vea tus peticiones, usa tu propio túnel: mosaik-mcp remote tunnel <tu dirección https>.",
    ], "mosaik-mcp daemon install\nmosaik-mcp remote on\nmosaik-mcp remote approve 123456"),
    "it": ("Dal web e dal telefono (MCP remoto)", [
        "Le app di IA che girano nel cloud, ChatGPT sul web e altri assistenti sul web e sul telefono, non possono avviare un programma sul tuo computer: usano un connettore a un indirizzo https pubblico. mosaik-mcp remote on ne dà uno al tuo computer, e i tuoi account restano lì. Incluso in MCP Pro e MCP Agent (gli invii di prova di Free non valgono).",
        "Aggiungi quell'indirizzo come connettore personalizzato nella tua app (in ChatGPT sul web: Plugins → + → Add custom MCP server, con OAuth; OpenAI lo offre con Business, Enterprise ed Edu, secondo i permessi del tuo spazio). Nel browser si apre una pagina di Mosaik: mostra l'app, dove tornerà, e ti fa scegliere cosa può fare, ma non concede nulla. Mostra un codice di 6 cifre che solo tu puoi approvare, sul tuo computer: mosaik-mcp remote approve <code>. Ogni chiamata remota finisce nel registro di audit, mosaik-mcp remote revoke esclude un'app, e il pulsante di arresto le esclude tutte.",
        "Cosa vede il relay: il relay di Mosaik gira su Cloudflare, dove termina l'HTTPS, come per qualsiasi sito ospitato lì. Mentre inoltra una richiesta, la ha in chiaro nella sua memoria; non conserva nulla, non registra nulla e non può creare token: vengono creati e verificati sul tuo computer. Se preferisci che nessun relay veda le tue richieste, usa il tuo tunnel: mosaik-mcp remote tunnel <il tuo indirizzo https>.",
    ], "mosaik-mcp daemon install\nmosaik-mcp remote on\nmosaik-mcp remote approve 123456"),
    "pt": ("Pela web e pelo celular (MCP remoto)", [
        "Os apps de IA que rodam na nuvem, o ChatGPT na web e outros assistentes na web e no celular, não conseguem iniciar um programa no seu computador: eles usam um conector em um endereço https público. O mosaik-mcp remote on dá um ao seu computador, e suas contas continuam nele. Incluído no MCP Pro e no MCP Agent (os envios de teste do Free não valem para ele).",
        "Adicione esse endereço como conector personalizado no seu app (no ChatGPT na web: Plugins → + → Add custom MCP server, com OAuth; a OpenAI oferece isso no Business, Enterprise e Edu, conforme as permissões do seu espaço). Uma página do Mosaik abre no seu navegador: ela mostra o app, para onde ele voltará, e deixa você escolher o que ele pode fazer, mas não concede nada. Ela mostra um código de 6 dígitos que só você pode aprovar, no seu computador: mosaik-mcp remote approve <code>. Cada chamada remota vai para o registro de auditoria, o mosaik-mcp remote revoke corta um app, e o botão de parada corta todos.",
        "O que o relay vê: o relay do Mosaik roda na Cloudflare, onde o HTTPS termina, como em qualquer site hospedado lá. Enquanto repassa uma requisição, ele a tem em texto claro na memória; não guarda nada, não registra nada e não pode criar tokens: eles são criados e verificados no seu computador. Se preferir que nenhum relay veja suas requisições, use seu próprio túnel: mosaik-mcp remote tunnel <seu endereço https>.",
    ], "mosaik-mcp daemon install\nmosaik-mcp remote on\nmosaik-mcp remote approve 123456"),
}


# mosaik-mcp's launch offer, as the licence server's MCP_PROMO runs it (keep the two in step): shown
# only between these UTC days, both included. Past "until" at build time it isn't written at all;
# a page built before is hidden by the browser once the day is over (and without JavaScript).
MCP_OFFER = {"from": "2026-12-18", "until": "2027-01-31"}
MONTHS = {"en": ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"],
          "fr": ["janvier", "février", "mars", "avril", "mai", "juin", "juillet", "août", "septembre", "octobre", "novembre", "décembre"],
          "de": ["Januar", "Februar", "März", "April", "Mai", "Juni", "Juli", "August", "September", "Oktober", "November", "Dezember"],
          "es": ["enero", "febrero", "marzo", "abril", "mayo", "junio", "julio", "agosto", "septiembre", "octubre", "noviembre", "diciembre"],
          "it": ["gennaio", "febbraio", "marzo", "aprile", "maggio", "giugno", "luglio", "agosto", "settembre", "ottobre", "novembre", "dicembre"],
          "pt": ["janeiro", "fevereiro", "março", "abril", "maio", "junho", "julho", "agosto", "setembro", "outubro", "novembro", "dezembro"]}


def day_words(lang: str, d) -> str:
    """A day as each language writes it: 31 January 2027, 1er janvier 2027, 31. Januar 2027,
    31 de enero de 2027, 31 gennaio 2027, 31 de janeiro de 2027."""
    m = MONTHS[lang][d.month - 1]
    if lang == "fr" and d.day == 1:
        return f"1er {m} {d.year}"
    if lang == "de":
        return f"{d.day}. {m} {d.year}"
    if lang in ("es", "pt"):
        return f"{d.day} de {m} de {d.year}"
    return f"{d.day} {m} {d.year}"


def mcp_offer(t: dict) -> str:
    """The offer's paragraph, or "" once it is over."""
    import datetime
    until = datetime.date.fromisoformat(MCP_OFFER["until"])
    if datetime.datetime.now(datetime.timezone.utc).date() > until:
        return ""
    words = day_words(t["lang"], until)
    start = f"{MCP_OFFER['from']}T00:00:00Z"
    end = f"{(until + datetime.timedelta(days=1)).isoformat()}T00:00:00Z"
    return (
        f'<p class="offer" data-from="{start}" data-until="{end}" hidden><strong>{e(t["mcp_offer_text"].format(until=words))}</strong></p>'
        '<script>document.querySelectorAll("p.offer[data-until]").forEach(function(p){var n=Date.now();'
        'if(n>=Date.parse(p.dataset.from)&&n<Date.parse(p.dataset.until))p.hidden=false})</script>'
    )


# The assistants named in turn in the demo's title, its window and its call (the name said, the
# app's window title).
AGENTS = [("Claude", "Claude Code"), ("Codex", "Codex"), ("Cursor", "Cursor"), ("Antigravity", "Antigravity"), ("Windsurf", "Windsurf")]


def agent_name(window=False):
    """The first assistant's name, the others listed for motion.js to show in turn."""
    names = "|".join(w if window else n for n, w in AGENTS)
    first = AGENTS[0][1] if window else AGENTS[0][0]
    return f'<span class="agent" data-agents="{e(names)}">{e(first)}</span>'


# Fictional, silent terminal sequence. The player and the video use identical lines.
DEMO = {
    "fr": {
        "title": "{agent} peut appeler sur",
        "and": "et",
        "intro": "Mosaik MCP relie votre assistant à six messageries depuis votre ordinateur. Il peut aussi passer et recevoir des appels sur Telegram et Discord.",
        "play": "Lire",
        "demo": "Simulation",
        "copy": "Copier",
        "copied": "Copié",
        "price": "Tarifs",
        "month": "Mensuel",
        "year": "Annuel",
        "trial": "3 appels de 90 secondes offerts avec Free. Appels inclus dans MCP Agent.",
        "lines": [
            "J’ai faim, commande-moi une pizza.",
            "D’accord, j’appelle votre pizzeria préférée.",
            "Pizzeria Forno, bonsoir !",
            "Bonsoir, je suis l’assistant d’Alex. Une margherita à emporter pour 20 h ?",
            "C’est noté, au nom d’Alex. À 20 h !",
            "C’est commandé ! Votre margherita sera prête à 20 h chez Forno."
        ],
        "pause": "Pause",
        "again": "Revoir",
        "calling": "Appel en cours…"
    },
    "en": {
        "title": "{agent} can make calls on",
        "and": "and",
        "intro": "Mosaik MCP connects your assistant to six messaging apps from your computer. It can also make and receive calls on Telegram and Discord.",
        "play": "Play",
        "demo": "Simulation",
        "copy": "Copy",
        "copied": "Copied",
        "price": "Pricing",
        "month": "Monthly",
        "year": "Yearly",
        "trial": "Try 3 calls of 90 seconds each on Free. Calling is included in MCP Agent.",
        "lines": [
            "I’m hungry. Order me a pizza.",
            "Sure, I’ll call your favorite pizzeria.",
            "Forno Pizza, good evening!",
            "Hi, I’m Alex’s assistant. One margherita for pickup at eight, please?",
            "Got it. One for Alex at eight!",
            "Ordered! Your margherita will be ready at Forno at 8 pm."
        ],
        "pause": "Pause",
        "again": "Replay",
        "calling": "Calling…"
    },
    "de": {
        "title": "{agent} telefoniert über",
        "and": "und",
        "intro": "Mit Mosaik MCP kann dein Assistent auf deinem Computer Kontakte anrufen, Unterhaltungen suchen und Nachrichten beantworten.",
        "play": "Abspielen",
        "demo": "Simulation",
        "copy": "Kopieren",
        "copied": "Kopiert",
        "price": "Preise",
        "month": "Monatlich",
        "year": "Jährlich",
        "trial": "3 Testanrufe à 90 Sekunden mit Free. Anrufe sind in MCP Agent enthalten.",
        "lines": [
            "Ich habe Hunger. Bestell mir eine Pizza.",
            "Gerne, ich rufe deine Lieblingspizzeria an.",
            "Pizzeria Forno, guten Abend!",
            "Hallo, ich bin Alex’ Assistent. Eine Margherita zum Abholen um acht, bitte.",
            "Geht klar. Für Alex um acht!",
            "Bestellt! Deine Margherita ist um 20 Uhr bei Forno fertig."
        ],
        "pause": "Pause",
        "again": "Wiederholen",
        "calling": "Rufe an…"
    },
    "es": {
        "title": "{agent} puede llamar por",
        "and": "e",
        "intro": "Con Mosaik MCP tu asistente puede llamar a contactos, buscar conversaciones y responder mensajes desde tu ordenador.",
        "play": "Reproducir",
        "demo": "Simulación",
        "copy": "Copiar",
        "copied": "Copiado",
        "price": "Precios",
        "month": "Mensual",
        "year": "Anual",
        "trial": "Prueba 3 llamadas de 90 segundos con Free. MCP Agent incluye llamadas.",
        "lines": [
            "Tengo hambre, pídeme una pizza.",
            "Vale, llamo a tu pizzería favorita.",
            "Pizzería Forno, ¡buenas noches!",
            "Hola, soy el asistente de Alex. ¿Una margarita para recoger a las ocho?",
            "¡Apuntado! Para Alex a las ocho.",
            "¡Pedido hecho! Tu margarita estará lista a las 20 h en Forno."
        ],
        "pause": "Pausa",
        "again": "Repetir",
        "calling": "Llamando…"
    },
    "it": {
        "title": "{agent} può chiamare su",
        "and": "e",
        "intro": "Con Mosaik MCP il tuo assistente può chiamare un contatto, cercare una conversazione e rispondere ai messaggi dal tuo computer.",
        "play": "Riproduci",
        "demo": "Simulazione",
        "copy": "Copia",
        "copied": "Copiato",
        "price": "Prezzi",
        "month": "Mensile",
        "year": "Annuale",
        "trial": "Prova 3 chiamate da 90 secondi con Free. Le chiamate sono incluse in MCP Agent.",
        "lines": [
            "Ho fame, ordinami una pizza.",
            "Certo, chiamo la tua pizzeria preferita.",
            "Pizzeria Forno, buonasera!",
            "Sono l’assistente di Alex. Una margherita da ritirare alle otto, per favore.",
            "Va bene, per Alex alle otto!",
            "Ordinata! La tua margherita sarà pronta da Forno alle 20."
        ],
        "pause": "Pausa",
        "again": "Rivedi",
        "calling": "Chiamata…"
    },
    "pt": {
        "title": "{agent} faz chamadas pelo",
        "and": "e",
        "intro": "Com o Mosaik MCP, o seu assistente pode ligar a um contacto, procurar uma conversa e responder a mensagens no computador.",
        "play": "Reproduzir",
        "demo": "Simulação",
        "copy": "Copiar",
        "copied": "Copiado",
        "price": "Preços",
        "month": "Mensal",
        "year": "Anual",
        "trial": "Experimente 3 chamadas de 90 segundos com o Free. O MCP Agent inclui chamadas.",
        "lines": [
            "Tenho fome, pede-me uma pizza.",
            "Claro, vou ligar à sua pizzaria preferida.",
            "Pizzaria Forno, boa noite!",
            "Sou o assistente do Alex. Uma margarita para levantar às oito, por favor.",
            "Combinado, para o Alex às oito!",
            "Pedido feito! A sua margarita estará pronta às 20 h na Forno."
        ],
        "pause": "Pausa",
        "again": "Repetir",
        "calling": "A ligar…"
    }
}


def networks(depth, names):
    items = "".join(f'<li><img src="{rel(depth)}assets/networks/{n.lower()}.svg" alt="" width="26" height="26">{n}</li>' for n in names)
    return f'<ul class="networks">{items}</ul>'


def scene(t, depth):
    c = DEMO[t["lang"]]
    prompt, reply, hello, order, answer, result = c["lines"]
    chat = "".join(f'<p><b>{speaker or agent_name()}</b><span>{e(line)}</span></p>' for speaker, line in (
        ("Forno", hello), (None, order), ("Forno", answer)))
    r = rel(depth)
    film = f'forno-{t["lang"]}.mp4'
    mp4 = f'<a href="{r}assets/video/{film}?{stamp("video/" + film)}" download>MP4 ↓</a>' if (OUT/"assets/video"/film).exists() else ''
    return f"""<figure id="demo" aria-label="{c['demo']}">
<div class="film">
<div class="silk" aria-hidden="true"><i></i><i></i><i></i></div>
<div class="window">
<div class="window-bar"><i></i><b>{agent_name(window=True)}</b><small>Mosaik MCP</small></div>
<div class="shell">
<p class="input"><span>❯</span><span>{e(prompt)}</span></p>
<p class="reply">{e(reply)}</p>
<p class="tool"><span>●</span> mosaik <b>·</b> call <b>→</b> Pizzeria Forno</p>
<p class="result">{e(result)}</p>
<div class="ring">
<div class="contact"><img src="{r}assets/networks/whatsapp.svg" width="30" height="30" alt="">
<div><b>Pizzeria Forno</b><small>WhatsApp · <span>{c['calling']}</span></small></div>
<div class="signal" aria-hidden="true"><i></i><i></i><i></i><i></i><i></i></div></div>
<div class="exchange">{chat}</div>
</div>
</div>
</div>
<div class="watermark">Mosaik MCP · {c['demo']}</div>
</div>
<figcaption>
<div class="playback" hidden>
<button class="toggle" aria-label="{c['play']}" data-play="{c['play']}" data-pause="{c['pause']}"><svg width="18" height="18" viewBox="0 0 20 20" aria-hidden="true"><path d="M4 3Q4 1 6 2L18 9Q20 10 18 11L6 18Q4 19 4 17Z"/><path d="M4 3H8V17H4ZM12 3H16V17H12Z"/></svg></button>
<button class="restart" aria-label="{c['again']}"><svg viewBox="0 0 24 24" width="19" height="19" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M4 10a8 8 0 1 1 1 7M4 4v6h6"/></svg></button>
<input type="range" min="0" max="12" step="0.01" value="0" aria-label="{c['demo']}">
<time>0:00 / 0:12</time></div>
{mp4}
</figcaption>
</figure>"""


def call_intro(t, depth):
    c = DEMO[t["lang"]]
    return f"""<section class="intro">
<h1>{c['title'].format(agent=agent_name())}<br><span>WhatsApp {c['and']} Instagram.</span></h1>
<p>{c['intro']}</p>
</section>
{scene(t, depth)}
<div class="trial"><div class="trial-links"><a class="install" href="#setup">{e(t['mcp_install'])} Mosaik MCP ↓</a><a class="ghost docs-link" href="{rel(depth)}mcp/docs/">{DOCS_LINK[t['lang']]} →</a></div>
<p>{c['trial']} <a href="#plans">{c['price']} ↘</a></p></div>
{networks(depth, ["WhatsApp", "Instagram", "Telegram", "Discord", "Signal", "Messenger"])}"""


# The /mcp page's link to the guide (/mcp/docs/, in English).
DOCS_LINK = {"en": "Read the docs", "fr": "Lire la doc (en anglais)", "de": "Zur Doku (Englisch)",
             "es": "Leer la guía (en inglés)", "it": "Leggi la guida (in inglese)", "pt": "Ler o guia (em inglês)"}


AGENT_SETUP = {
    "en": (
        "Copy prompt",
        "Set up Mosaik MCP for me. Run `npx -y mosaik-mcp setup --yes`: it adds Mosaik to my AI apps and keeps it running in the background. Then start `mosaik-mcp login` in the background (or `npx -y mosaik-mcp login` if that command isn't found): it opens a page in my browser where I connect my accounts myself; give me the address it prints in case the page doesn't open. Check everything with `mosaik-mcp doctor`, then tell me to restart my AI app so that the Mosaik tools show up.",
        "Paste it into an assistant that can run commands, like Claude Code, Codex or Cursor. It adds Mosaik to the AI apps it finds and starts it with your computer. No account is connected without you, and nothing is sent unless you ask.",
    ),
    "fr": (
        "Copier le prompt",
        "Installe Mosaik MCP pour moi. Lance `npx -y mosaik-mcp setup --yes` : il ajoute Mosaik à mes applis d'IA et le garde en marche en arrière-plan. Lance ensuite `mosaik-mcp login` en arrière-plan (ou `npx -y mosaik-mcp login` si la commande est introuvable) : il ouvre une page dans mon navigateur où je connecte mes comptes moi-même ; donne-moi l'adresse qu'il affiche au cas où la page ne s'ouvre pas. Vérifie tout avec `mosaik-mcp doctor`, puis dis-moi de redémarrer mon appli d'IA pour que les outils Mosaik apparaissent.",
        "À coller dans un assistant qui peut lancer des commandes, comme Claude Code, Codex ou Cursor. Il ajoute Mosaik aux applis d'IA qu'il trouve et le démarre avec votre ordinateur. Aucun compte n'est connecté sans vous, et rien n'est envoyé sans votre demande.",
    ),
    "de": (
        "Prompt kopieren",
        "Richte Mosaik MCP für mich ein. Führe `npx -y mosaik-mcp setup --yes` aus: Es fügt Mosaik meinen KI-Apps hinzu und lässt es im Hintergrund laufen. Starte dann `mosaik-mcp login` im Hintergrund (oder `npx -y mosaik-mcp login`, falls der Befehl nicht gefunden wird): Es öffnet eine Seite in meinem Browser, auf der ich meine Konten selbst verbinde; gib mir die angezeigte Adresse, falls sich die Seite nicht öffnet. Prüfe alles mit `mosaik-mcp doctor` und sag mir dann, dass ich meine KI-App neu starten soll, damit die Mosaik-Werkzeuge erscheinen.",
        "Füge es in einen Assistenten ein, der Befehle ausführen kann, wie Claude Code, Codex oder Cursor. Er fügt Mosaik den gefundenen KI-Apps hinzu und startet es mit deinem Computer. Kein Konto wird ohne dich verbunden, und nichts wird ohne deine Bitte gesendet.",
    ),
    "es": (
        "Copiar prompt",
        "Configura Mosaik MCP por mí. Ejecuta `npx -y mosaik-mcp setup --yes`: añade Mosaik a mis apps de IA y lo mantiene en segundo plano. Después inicia `mosaik-mcp login` en segundo plano (o `npx -y mosaik-mcp login` si no encuentra el comando): abre una página en mi navegador donde conecto mis cuentas yo mismo; dame la dirección que muestra por si la página no se abre. Comprueba todo con `mosaik-mcp doctor` y luego dime que reinicie mi app de IA para que aparezcan las herramientas de Mosaik.",
        "Pégalo en un asistente que pueda ejecutar comandos, como Claude Code, Codex o Cursor. Añade Mosaik a las apps de IA que encuentra y lo inicia con tu ordenador. Ninguna cuenta se conecta sin ti, y no se envía nada que no pidas.",
    ),
    "it": (
        "Copia prompt",
        "Configura Mosaik MCP per me. Esegui `npx -y mosaik-mcp setup --yes`: aggiunge Mosaik alle mie app di IA e lo tiene attivo in background. Poi avvia `mosaik-mcp login` in background (o `npx -y mosaik-mcp login` se il comando non si trova): apre una pagina nel mio browser dove collego io i miei account; dammi l'indirizzo che mostra nel caso la pagina non si apra. Controlla tutto con `mosaik-mcp doctor`, poi dimmi di riavviare la mia app di IA perché compaiano gli strumenti di Mosaik.",
        "Incollalo in un assistente che può eseguire comandi, come Claude Code, Codex o Cursor. Aggiunge Mosaik alle app di IA che trova e lo avvia con il tuo computer. Nessun account viene collegato senza di te, e non viene inviato nulla che tu non chieda.",
    ),
    "pt": (
        "Copiar prompt",
        "Configure o Mosaik MCP para mim. Rode `npx -y mosaik-mcp setup --yes`: ele adiciona o Mosaik aos meus apps de IA e o mantém rodando em segundo plano. Depois inicie `mosaik-mcp login` em segundo plano (ou `npx -y mosaik-mcp login` se o comando não for encontrado): ele abre uma página no meu navegador onde eu mesmo conecto minhas contas; me dê o endereço que ele mostra caso a página não abra. Verifique tudo com `mosaik-mcp doctor` e depois me diga para reiniciar meu app de IA para que as ferramentas do Mosaik apareçam.",
        "Cole num assistente que possa rodar comandos, como Claude Code, Codex ou Cursor. Ele adiciona o Mosaik aos apps de IA que encontrar e o inicia com o seu computador. Nenhuma conta é conectada sem você, e nada é enviado sem o seu pedido.",
    ),
}


def agent_setup(t):
    label, prompt, hint = AGENT_SETUP[t["lang"]]
    return f"""<div class="agent-setup">
<p data-content>{e(prompt)}</p>
<button class="button" data-copy data-done="{DEMO[t['lang']]['copied']}" hidden>{e(label)}</button>
<p class="note">{e(hint)}</p>
</div>"""


def commands(t):
    c = DEMO[t["lang"]]
    variants = {
        "Setup": "npx -y mosaik-mcp setup",
        "Claude Code": "claude mcp add -s user mosaik -- npx -y mosaik-mcp",
        "Codex": "codex mcp add mosaik -- npx -y mosaik-mcp",
        "Cursor": '{"mcpServers":{"mosaik":{"command":"npx","args":["-y","mosaik-mcp"]}}}',
    }
    options = "".join(f'<button aria-pressed="{str(i==0).lower()}" data-code="{e(value)}">{name}</button>' for i,(name,value) in enumerate(variants.items()))
    return f"""<div class="commands">
<div class="switch" hidden>{options}</div>
<small hidden>~/.cursor/mcp.json</small>
<div class="terminal"><code data-content>{variants['Setup']}</code><button data-copy data-done="{c['copied']}" hidden>{c['copy']}</button></div></div>"""


PLAN_COPY = {
    "fr": ("Lecture, recherche et transcription", "Envois, programmation et MCP sur HTTP", "Appels, automatisations et API REST", "Conditions et essais"),
    "en": ("Read, search and transcribe", "Send, schedule and use MCP over HTTP", "Calls, automations and REST API", "Terms and trials"),
    "de": ("Lesen, Suchen und Transkribieren", "Versand, Planung und MCP über HTTP", "Anrufe, Automatisierungen und REST-API", "Bedingungen und Testphase"),
    "es": ("Lectura, búsqueda y transcripción", "Envíos, programación y MCP por HTTP", "Llamadas, automatizaciones y API REST", "Condiciones y pruebas"),
    "it": ("Lettura, ricerca e trascrizione", "Invii, pianificazione e MCP su HTTP", "Chiamate, automazioni e API REST", "Condizioni e prove"),
    "pt": ("Leitura, pesquisa e transcrição", "Envios, agendamento e MCP por HTTP", "Chamadas, automações e API REST", "Condições e testes"),
}


def plan_summary(t):
    c = DEMO[t["lang"]]
    copy = PLAN_COPY[t["lang"]]
    return f"""<div class="table-wrap prices"><table>
<thead><tr><th>Mosaik MCP</th><th>{c['month']}</th><th>{c['year']}</th></tr></thead>
<tbody><tr><th scope="row">Free<small>{copy[0]}</small></th><td>0 €</td><td>0 €</td></tr>
<tr><th scope="row">MCP Pro<small>{copy[1]}</small></th><td>12 €</td><td>120 €</td></tr>
<tr><th scope="row">MCP Agent<small>{copy[2]}</small></th><td>25 €</td><td>240 €</td></tr></tbody></table></div>"""


def mcp(t: dict) -> str:
    m = MCP_PAGE[t["lang"]]
    readme = f"{rel(1 if t['lang'] == 'en' else 2)}mcp/docs/"
    clients = "".join(f"<tr><th scope=\"row\">{e(a)}</th><td data-col=\"\"><code>{e(b)}</code></td></tr>" for a, b in m["clients"])
    parts = {
        t["mcp_install"]: (
            f'{agent_setup(t)}{commands(t)}<p class="note">{e(t["mcp_install_text"])}</p>'
            f'<details><summary>{e(m["clients_lead"])}</summary><div class="table-wrap"><table><tbody>{clients}</tbody></table></div>'
            f'<p>{e(t["mcp_install_more"])} <a href="{readme}">{e(m["clients_more"])}</a></p></details>'
        ),
        m["plans"]: (
            plan_summary(t) + mcp_offer(t)
            + f'<details><summary>{PLAN_COPY[t["lang"]][3]}</summary>'
            + "".join(f'<p>{e(paragraph)}</p>' for paragraph in re.split(r"(?=MCP (?:Pro|Agent) \()", t["mcp_price_text"]))
            + f'</details><details><summary>{e(m["plans"])}</summary>' + table(*mcp_grid())
            + (f'<p class="note">{e(t["mcp_grid_note"])}</p>' if t["mcp_grid_note"] else "") + "</details>"
        ),
        t["mcp_account"]: f'<p>{e(t["mcp_account_text"])}</p>',
        m["compare"]: table(m["compare_cols"], m["compare_rows"], MCP_SOURCES, me=True) + f'<p class="note">{e(m["compare_note"])}</p>',
        m["safety"]: f'<p>{e(m["safety_text"])}</p>' + table(m["safety_cols"], m["safety_rows"]),
    }
    r_title, r_text, r_code = MCP_REMOTE[t["lang"]]
    parts[r_title] = f'<p>{e(r_text[0])}</p><pre><code>{e(r_code)}</code></pre>' + "".join(f"<p>{e(x)}</p>" for x in r_text[1:])

    order = [t["mcp_install"], m["plans"], *(a for a, _ in t["mcp"]),
             t["mcp_account"], r_title, m["compare"], m["safety"]]
    depth = 1 if t["lang"] == "en" else 2
    texts = dict(t["mcp"])
    primary, articles = [], []
    for title in order:
        anchor = slug(title)
        label = DEMO[t["lang"]]["price"] if title == m["plans"] else title

        body = parts.get(title) or f"<p>{e(texts[title])}</p>"
        target = ' id="setup"' if title == t["mcp_install"] else ' id="plans"' if title == m["plans"] else ""
        if target:
            primary.append(f'<section class="section guide" id="{anchor}"><h2{target}>{e(label)}</h2><div>{body}</div></section>')
        else:
            articles.append(f'<details id="{anchor}"><summary>{e(label)}</summary>{body}</details>')
    return (
        head(t, "mcp", t["mcp_title"], m["promise"], depth, [])
        + '<div class="page-frame">'
        + nav(t, "mcp", depth)
        + '<main>' + call_intro(t, depth)
        + "".join(primary)
        + f"""<div class="section guide" id="docs">
<h2>FAQ</h2><div class="doc mcp">{''.join(articles)}
<p class="note"><a href="{readme}">GitHub · rust/mosaik-mcp</a> · <a href="{DISCORD}">Discord</a></p>
</div></div></main>"""
        + footer(t, depth, "mcp")
    )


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
<p class="eyebrow">Mosaik App</p>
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
<link rel="icon" href="../assets/icon.png?{stamp('icon.png')}" type="image/png">
<link rel="stylesheet" href="../assets/style.css?{stamp('style.css')}">
</head>
<body>
<main class="page center">
<img src="../assets/icon.png?{stamp('icon.png')}" alt="Mosaik" width="96" height="96">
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
<link rel="icon" href="/Mosaik/assets/icon.png?{stamp('icon.png')}" type="image/png">
<link rel="stylesheet" href="/Mosaik/assets/style.css?{stamp('style.css')}">
</head>
<body>
<main class="page center">
<img src="/Mosaik/assets/icon.png?{stamp('icon.png')}" alt="Mosaik" width="96" height="96">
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
        f"- Source code: {REPO} (source-available, PolyForm Strict 1.0.0)",
        f"- Privacy policy: {PRIVACY}",
        "",
        "## Pages",
        "",
        f"- [Home]({url('en', 'home')}): what Mosaik does, networks, plans",
        f"- [FAQ]({url('en', 'faq')}): questions and answers",
        f"- [Privacy]({url('en', 'privacy')}): how data is handled",
        f"- [Compare]({url('en', 'compare')}): Mosaik, Beeper and Chesly side by side",
        f"- [For AI agents]({url('en', 'mcp')}): mosaik-mcp, an MCP server giving AI assistants the user's messaging apps",
        f"- [Mosaik MCP guide]({url('en', 'guide')}): everything mosaik-mcp can do (plain text: {BASE}/mcp/docs.md)",
        f"- [Accueil (français)]({url('fr', 'home')})",
        f"- [Questions (français)]({url('fr', 'faq')})",
        *[f"- [mosaik-mcp ({LANG_NAMES[l]})]({url(l, 'mcp')})" for l in MCP_LANGS if l != "en"],
        "",
        "## Questions and answers",
        "",
    ]
    for q, a in t["faq"]:
        lines += [f"### {q}", "", a, ""]
    lines += ["## Mosaik for AI agents (mosaik-mcp)", "", t["mcp_description"], "",
              "Install: `npx -y mosaik-mcp setup` (or run `npx -y mosaik-mcp` as an MCP server over stdio). Source: " + REPO + "/tree/main/rust/mosaik-mcp", ""]
    for q, a in t["mcp"] + [(t["mcp_price"], t["mcp_price_text"]), (t["mcp_account"], t["mcp_account_text"])]:
        lines += [f"### {q}", "", a, ""]
    return "\n".join(lines)


def sitemap() -> str:
    entries = []
    for page in PAGES:
        alts = "".join(f'<xhtml:link rel="alternate" hreflang="{l}" href="{url(l, page)}"/>' for l in langs_of(page))
        for lang in langs_of(page):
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


def taller(im, screen):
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
    # The account switcher already has an unusually large empty gutter before
    # the first chat. Keep a normal inset and share the extra height between
    # the chat rows instead. Only reflow uniform scanlines in this layout.
    if screen == "accounts":
        gutter = next(((a,b) for a,b in runs if .20*h < a < .25*h and b-a > .05*h), None)
        if gutter:
            start, end = gutter
            inset = round(w * .056)
            gap = end - start - inset
            rows = [(a,b) for a,b in runs if a > end and b < .9*h]
            if rows and gap > 0:
                # Replace the gutter with its shorter layout run. The original
                # PNG and the dimensions of every visible element stay intact.
                compact = Image.new("RGB", (w, h-gap))
                compact.paste(im.crop((0, 0, w, start+inset)))
                compact.paste(im.crop((0, end, w, h)), (0, start+inset))
                im, h, extra = compact, h-gap, extra+gap
                head = [(a,b) for a,b in runs if b < .08*h]
                runs = head + [(a-gap, b-gap) for a,b in rows]
    # In proportion to each band's height, no band more than doubled while others can grow.
    size = [b - a for a, b in runs]
    add = [0] * len(runs)
    left = extra
    if screen == "accounts":
        # First the header gets the air it has on the other screens (above the clock, then above
        # the title); the rest is divided evenly between the rows, where one separator can have a
        # run on either side.
        top = [i for i, (a, b) in enumerate(runs) if b < .08*h][:2]
        for i, px in zip(top, (26, 22)):
            add[i] = px
            extra -= px
        rows = [i for i in range(len(runs)) if runs[i][0] > .2*h]
        for k, i in enumerate(rows):
            add[i] = round((k+1)*extra/len(rows)) - round(k*extra/len(rows))
        left = 0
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
    out = Image.new("RGB", (w, h + sum(add)))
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
        taller(Image.open(png), n).save(webp, "WEBP", quality=88, method=6)


def main() -> None:
    webp_copies()
    for lang, t in T.items():
        prefix = "" if lang == "en" else "fr/"
        write(f"{prefix}index.html", home(t))
        write(f"{prefix}faq/index.html", faq(t))
        write(f"{prefix}privacy/index.html", privacy(t))
        write(f"{prefix}compare/index.html", compare(t))
        write(f"{prefix}mcp/index.html", mcp(t))
    # The /mcp page in the languages the rest of the site doesn't have yet.
    for lang, more in MCP_T.items():
        write(f"{lang}/mcp/index.html", mcp({**T["en"], **more}))
    write("mcp/docs/index.html", guide())
    write("mcp/docs.md", GUIDE.read_text(encoding="utf-8"))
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
