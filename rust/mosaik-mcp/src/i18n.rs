//! The words a person reads in the terminal (the CLI, setup, doctor, account, the questions asked
//! before a call or a deletion), in the system's language: English, French, German, Spanish,
//! Italian or Portuguese; English otherwise.
//!
//! What the AI reads (tool descriptions, schemas, results, the catalog, the skill) stays in
//! English: the assistant already answers in the user's language.
//!
//! The English text is the key: `t("Nothing was stopped.")`, `tf("Unknown network {}.", &[n])`.
//! A text missing from the table is shown in English. Tests check that every text the code asks
//! for is in the table, with the same `{}` and the same numbers in each language.

use std::sync::OnceLock;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    En,
    Fr,
    De,
    Es,
    It,
    Pt,
}

impl Lang {
    pub const ALL: [Lang; 6] = [Lang::En, Lang::Fr, Lang::De, Lang::Es, Lang::It, Lang::Pt];

    pub fn code(self) -> &'static str {
        match self {
            Lang::En => "en",
            Lang::Fr => "fr",
            Lang::De => "de",
            Lang::Es => "es",
            Lang::It => "it",
            Lang::Pt => "pt",
        }
    }

    /// From a locale or a language tag: "fr_FR.UTF-8", "de-CH", "pt_BR", "it". None: another
    /// language, or "C"/"POSIX".
    pub fn parse(s: &str) -> Option<Lang> {
        let s = s.trim().to_ascii_lowercase();
        let code = s.split(['_', '-', '.', '@']).next().unwrap_or("");
        Some(match code {
            "en" => Lang::En,
            "fr" => Lang::Fr,
            "de" => Lang::De,
            "es" => Lang::Es,
            "it" => Lang::It,
            "pt" => Lang::Pt,
            _ => return None,
        })
    }

    /// Index in the table's translations (None for English).
    fn slot(self) -> Option<usize> {
        match self {
            Lang::En => None,
            Lang::Fr => Some(0),
            Lang::De => Some(1),
            Lang::Es => Some(2),
            Lang::It => Some(3),
            Lang::Pt => Some(4),
        }
    }
}

/// The language from the environment, as gettext reads it: MOSAIK_MCP_LANG first (to choose),
/// then LANGUAGE (a list, unless the locale is exactly "C" or "POSIX"), LC_ALL, LC_MESSAGES,
/// LANG. "C.UTF-8" doesn't hide LANGUAGE: it is often only a default (containers, some desktops
/// that set LANGUAGE from the user's choice). None: nothing set.
pub fn from_env(var: &dyn Fn(&str) -> Option<String>) -> Option<Lang> {
    let get = |k: &str| var(k).map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
    if let Some(v) = get("MOSAIK_MCP_LANG") {
        return Some(Lang::parse(&v).unwrap_or(Lang::En));
    }
    let locale = ["LC_ALL", "LC_MESSAGES", "LANG"].iter().find_map(|k| get(k));
    let c = locale.as_deref().is_some_and(|l| l == "C" || l == "POSIX");
    if !c {
        if let Some(list) = get("LANGUAGE") {
            if let Some(l) = list.split(':').find_map(Lang::parse) {
                return Some(l);
            }
        }
    }
    locale.map(|l| Lang::parse(&l).unwrap_or(Lang::En))
}

/// The system's own setting, when the environment says nothing (an app started from the Dock or
/// the Start menu): macOS's AppleLocale.
#[cfg(target_os = "macos")]
fn from_system() -> Option<Lang> {
    let out = std::process::Command::new("defaults").args(["read", "-g", "AppleLocale"]).output().ok()?;
    Lang::parse(&String::from_utf8_lossy(&out.stdout))
}

/// Windows' user locale ("fr-FR").
#[cfg(windows)]
fn from_system() -> Option<Lang> {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetUserDefaultLocaleName(name: *mut u16, len: i32) -> i32;
    }
    let mut buf = [0u16; 85];
    // SAFETY: the buffer and its length in UTF-16 units, as the call expects.
    let n = unsafe { GetUserDefaultLocaleName(buf.as_mut_ptr(), buf.len() as i32) };
    if n <= 1 {
        return None;
    }
    Lang::parse(&String::from_utf16_lossy(&buf[..(n - 1) as usize]))
}

#[cfg(not(any(target_os = "macos", windows)))]
fn from_system() -> Option<Lang> {
    None
}

/// This process's language (read once).
pub fn lang() -> Lang {
    static LANG: OnceLock<Lang> = OnceLock::new();
    *LANG.get_or_init(|| from_env(&|k| std::env::var(k).ok()).or_else(from_system).unwrap_or(Lang::En))
}

/// `en` in language `l`.
pub fn tr(l: Lang, en: &'static str) -> &'static str {
    let Some(i) = l.slot() else { return en };
    if en == HELP[0] {
        return HELP[i + 1];
    }
    TABLE.iter().find(|(k, _)| *k == en).map_or(en, |(_, t)| t[i])
}

/// `en` in this process's language.
pub fn t(en: &'static str) -> &'static str {
    tr(lang(), en)
}

/// `en` in language `l`, each `{}` replaced by the next of `args`.
pub fn trf(l: Lang, en: &'static str, args: &[&str]) -> String {
    let mut out = String::new();
    let mut args = args.iter();
    let mut parts = tr(l, en).split("{}").peekable();
    while let Some(p) = parts.next() {
        out.push_str(p);
        if parts.peek().is_some() {
            out.push_str(args.next().copied().unwrap_or(""));
        }
    }
    out
}

/// `en` in this process's language, each `{}` replaced by the next of `args`.
pub fn tf(en: &'static str, args: &[&str]) -> String {
    trf(lang(), en, args)
}

/// The engine's sign-in texts (instructions, field and method names), from the app's own
/// translations (tools/gen-engine-i18n.py). Shown in English when the table hasn't them.
pub fn engine(l: Lang, en: &str) -> String {
    static ENGINE: OnceLock<serde_json::Value> = OnceLock::new();
    let t = ENGINE.get_or_init(|| serde_json::from_str(include_str!("engine_i18n.json")).unwrap_or_default());
    if let Some(x) = t[l.code()][en].as_str() {
        return x.to_string();
    }
    // Texts mosaik-mcp adds to the engine's (its own table).
    match l.slot() {
        Some(i) => TABLE.iter().find(|(k, _)| *k == en).map_or(en, |(_, t)| t[i]).to_string(),
        None => en.to_string(),
    }
}

/// A sign-in step (login::summary) with its texts in language `l`.
pub fn engine_step(l: Lang, s: &mut serde_json::Value) {
    if l == Lang::En {
        return;
    }
    if let Some(t) = s["instructions"].as_str() {
        s["instructions"] = engine(l, t).into();
    }
    for f in s["fields"].as_array_mut().into_iter().flatten() {
        if let Some(t) = f["name"].as_str() {
            f["name"] = engine(l, t).into();
        }
    }
}

/// "[Y/n]" or "[y/N]" with the language's own letter for yes.
pub fn yes_no(default_yes: bool) -> String {
    let y = t("y");
    if default_yes { format!("[{}/n]", y.to_uppercase()) } else { format!("[{y}/N]") }
}

/// Whether an answer means yes, in any of the six languages (y, yes, o, oui, j, ja, s, sí, sim).
pub fn is_yes(answer: &str) -> bool {
    let a = answer.trim().to_lowercase();
    // Only a yes in one of the languages (stop, skip, jamais, non… are no).
    matches!(a.as_str(), "y" | "yes" | "o" | "oui" | "j" | "ja" | "s" | "si" | "sí" | "sim" | "ok")
}

/// A price: "12.50 €" in English, "12,50 €" elsewhere, "25 €" without cents.
pub fn money(l: Lang, cents: i64, currency: &str) -> String {
    let sep = if l == Lang::En { "." } else { "," };
    let n = if cents % 100 == 0 { format!("{}", cents / 100) } else { format!("{}{sep}{:02}", cents / 100, (cents % 100).abs()) };
    match currency.to_ascii_lowercase().as_str() {
        "eur" => format!("{n} €"),
        "chf" => format!("CHF {n}"),
        "usd" if l == Lang::En => format!("${n}"),
        "usd" => format!("{n} $"),
        "" => n,
        other => format!("{n} {}", other.to_ascii_uppercase()),
    }
}

const MONTHS: [[&str; 12]; 6] = [
    ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"],
    ["janvier", "février", "mars", "avril", "mai", "juin", "juillet", "août", "septembre", "octobre", "novembre", "décembre"],
    ["Januar", "Februar", "März", "April", "Mai", "Juni", "Juli", "August", "September", "Oktober", "November", "Dezember"],
    ["enero", "febrero", "marzo", "abril", "mayo", "junio", "julio", "agosto", "septiembre", "octubre", "noviembre", "diciembre"],
    ["gennaio", "febbraio", "marzo", "aprile", "maggio", "giugno", "luglio", "agosto", "settembre", "ottobre", "novembre", "dicembre"],
    ["janeiro", "fevereiro", "março", "abril", "maio", "junho", "julho", "agosto", "setembro", "outubro", "novembro", "dezembro"],
];

/// A day in words: "31 January 2027", "1er janvier 2027", "31. Januar 2027", "31 de enero de 2027".
pub fn date(l: Lang, year: i64, month: usize, day: u32) -> String {
    let m = MONTHS[Lang::ALL.iter().position(|x| *x == l).unwrap_or(0)].get(month.wrapping_sub(1)).copied().unwrap_or("");
    match l {
        Lang::En | Lang::It => format!("{day} {m} {year}"),
        Lang::Fr if day == 1 => format!("1er {m} {year}"),
        Lang::Fr => format!("{day} {m} {year}"),
        Lang::De => format!("{day}. {m} {year}"),
        Lang::Es | Lang::Pt => format!("{day} de {m} de {year}"),
    }
}

/// "/month", "/mois"…, or " every 3 months", " tous les 3 mois"…
pub fn per(l: Lang, interval: &str, count: i64) -> String {
    let (one, many) = match (interval, l) {
        ("", _) => return String::new(),
        ("day", _) => (tr(l, "day"), tr(l, "days")),
        ("week", _) => (tr(l, "week"), tr(l, "weeks")),
        ("year", _) => (tr(l, "year"), tr(l, "years")),
        _ => (tr(l, "month"), tr(l, "months")),
    };
    if count == 1 { format!("/{one}") } else { format!(" {}", trf(l, "every {} {}", &[&count.to_string(), many])) }
}

/// The help (`mosaik-mcp help`): English, then fr, de, es, it, pt.
pub fn help() -> &'static str {
    t(HELP[0])
}

const HELP: [&str; 6] = [
    "mosaik-mcp: your WhatsApp, Instagram, Messenger, Telegram, Signal and Discord for AI agents.

Usage:
  mosaik-mcp                         MCP server on stdio (what AI apps launch)
  mosaik-mcp login <network> [method]  connect an account in this terminal (whatsapp, instagram, messenger, telegram, signal,
                                     discord)
  mosaik-mcp status                  your accounts and their state
  mosaik-mcp chats [network]         the latest chats
  mosaik-mcp call <method> [json]    any engine method, e.g. call set_muted '{\"room_id\":\"…\",\"until\":-1}'
  mosaik-mcp script <file|->         run a Rhai script (MCP Agent; see `mosaik-mcp skill print scripting`)
  mosaik-mcp tool <tool> [json]      any MCP tool by name, e.g. tool list_chats '{\"unread_only\":true}'
  mosaik-mcp explore [path] [-q words]  the tree of everything the engine can do
  mosaik-mcp daemon                  keep the accounts connected for scripts, the CLI and the remote MCP
  mosaik-mcp daemon install | uninstall | status   start it with the computer (a background service)
  mosaik-mcp remote on | off | status | clients | revoke | approve   the remote MCP: ChatGPT, Claude on the web and phone (MCP Pro)
  mosaik-mcp setup [--yes]           set it up (simple or advanced): adds it to your AI apps, connects a network
  mosaik-mcp doctor [--share]        check everything (accounts, voices, plan, trials left, limits) and print client configs
  mosaik-mcp upgrade [pro|agent] [monthly|yearly]   MCP Pro or MCP Agent (7 days free): pay on Stripe's page,
                                     the plan activates here automatically
  mosaik-mcp account                 your subscription: plan, renewal, price, cancellation, devices, and the licence key
                                     for the Mosaik app (Mosaik App Premium included); also `mosaik-mcp plan`
  mosaik-mcp manage                  your subscription on Stripe: change the card, cancel, invoices
  mosaik-mcp activate <key>          add a licence key you already have (e.g. on another computer)
  mosaik-mcp panic [why]             stop everything that sends, at once (messages, calls, automations…)
  mosaik-mcp resume                  turn sending back on
  mosaik-mcp limits [show|set <network|global> messages_per_hour=N …|set calls max_minutes=5 silence_seconds=20|set confirm auto|strict|off|reset [network]|off|on]
                                     send limits, per network and account (defaults: WhatsApp and similar 120/h 500/day,
                                     Instagram, Snapchat, TikTok 60/h 200/day)
  mosaik-mcp token create <name> [--write] [--tools a,b] [--networks whatsapp,…] [--chats id,…] [--files] [--incoming [--allow post,files]]
                                     an HTTP access token (read-only unless --write), shown once; limiting it
                                     to some tools, networks or chats needs MCP Pro
                                     --files: may send files of this computer by their path; --incoming: for flows
                                     started by incoming messages (n8n…): never a call, a broadcast or a deletion
  mosaik-mcp token list | revoke <name> | audit [n]   the tokens; who did what over HTTP (audit: MCP Pro)
  mosaik-mcp http [addr] [--insecure-public]   the MCP over HTTP at /mcp (MCP Pro) and the REST API at /v1
                                     (MCP Agent); 10 trial runs in all on Free. Default 127.0.0.1:8765; any other address
                                     only with --insecure-public (plain HTTP: put your own HTTPS proxy in front)
  mosaik-mcp whisper install [tiny|base|small]   download the speech-to-text model (default base, 60 MB;
                                     checked by its SHA-256; all plans; Linux x64 and Windows x64)
  mosaik-mcp voice install [fr] [en]             a voice that reads text aloud on this computer (Linux; piper,
                                     French and English, about 165 MB, checked by SHA-256)
  mosaik-mcp whisper status          the models on this computer
  mosaik-mcp skill install [dir]     install the `mosaik` skill (default: ~/.claude/skills)
  mosaik-mcp skill print [file]      print the skill (SKILL.md, scripting, workflows)
  mosaik-mcp connect [network] [--minutes 30] [--url https://…] | list | revoke <id>   a link to a page where someone connects an account (MCP Pro)
  mosaik-mcp webhook add <url> [types…] | list | remove|test|replay <id> events sent, signed, to your server (MCP Agent)
  mosaik-mcp wake set '<command>' | show | test | off   a command run when a call rings (wakes an agent)
  mosaik-mcp openapi                    the REST API's OpenAPI 3.1 document

Options:
  --no-limits        no send limits for this run
  --tools <profile>  the tools the AI gets, to keep its context small: read, reply, chat, calls, full (default),
                     or tool names (a,b,c); also MOSAIK_MCP_TOOLS, or /mcp?tools=… over HTTP
  --data-dir <dir>   where the engine keeps its data (default: your data folder / mosaik-mcp; or MOSAIK_MCP_DATA)
  --experimental     also Snapchat, TikTok, LinkedIn, Slack, RCS and SMS (beta, off by default; or MOSAIK_MCP_EXPERIMENTAL=1)

Language: the system's language (English, French, German, Spanish, Italian, Portuguese); MOSAIK_MCP_LANG=en to choose.
Add it to Claude Code:  claude mcp add mosaik -- mosaik-mcp
More: https://github.com/kota-zo/Mosaik · Help: https://discord.gg/Nzz67Vp6ZQ (paste the report from mosaik-mcp doctor --share)",
    // fr
    "mosaik-mcp : vos WhatsApp, Instagram, Messenger, Telegram, Signal et Discord pour les agents IA.

Utilisation :
  mosaik-mcp                         serveur MCP sur stdio (ce que lancent les applis d'IA)
  mosaik-mcp login <network> [method]  connecter un compte dans ce terminal (whatsapp, instagram, messenger, telegram, signal,
                                     discord)
  mosaik-mcp status                  vos comptes et leur état
  mosaik-mcp chats [network]         les dernières discussions
  mosaik-mcp call <method> [json]    n'importe quelle méthode du moteur, ex. call set_muted '{\"room_id\":\"…\",\"until\":-1}'
  mosaik-mcp script <file|->         lancer un script Rhai (MCP Agent ; voir `mosaik-mcp skill print scripting`)
  mosaik-mcp tool <tool> [json]      n'importe quel outil MCP par son nom, ex. tool list_chats '{\"unread_only\":true}'
  mosaik-mcp explore [path] [-q words]  l'arbre de tout ce que fait le moteur
  mosaik-mcp daemon                  garder les comptes connectés pour les scripts, la CLI et le MCP à distance
  mosaik-mcp daemon install | uninstall | status   le démarrer avec l'ordinateur (un service en arrière-plan)
  mosaik-mcp remote on | off | status | clients | revoke | approve   le MCP à distance : ChatGPT, Claude sur le web et le téléphone (MCP Pro)
  mosaik-mcp setup [--yes]           l'installer (simple ou avancé) : l'ajoute à vos applis d'IA, connecte un réseau
  mosaik-mcp doctor [--share]        tout vérifier (comptes, voix, offre, essais restants, limites) et afficher les configs des clients
  mosaik-mcp upgrade [pro|agent] [monthly|yearly]   MCP Pro ou MCP Agent (7 jours gratuits) : paiement sur la page de Stripe,
                                     l'offre s'active ici d'elle-même
  mosaik-mcp account                 votre abonnement : offre, renouvellement, prix, résiliation, appareils, et la clé de licence
                                     pour l'appli Mosaik (Mosaik App Premium inclus) ; aussi `mosaik-mcp plan`
  mosaik-mcp manage                  votre abonnement chez Stripe : changer de carte, résilier, factures
  mosaik-mcp activate <key>          ajouter une clé de licence que vous avez déjà (ex. sur un autre ordinateur)
  mosaik-mcp panic [why]             arrêter d'un coup tout ce qui envoie (messages, appels, automatisations…)
  mosaik-mcp resume                  réactiver les envois
  mosaik-mcp limits [show|set <network|global> messages_per_hour=N …|set calls max_minutes=5 silence_seconds=20|set confirm auto|strict|off|reset [network]|off|on]
                                     limites d'envoi, par réseau et par compte (par défaut : WhatsApp et similaires 120/h 500/jour,
                                     Instagram, Snapchat, TikTok 60/h 200/jour)
  mosaik-mcp token create <name> [--write] [--tools a,b] [--networks whatsapp,…] [--chats id,…] [--files] [--incoming [--allow post,files]]
                                     un jeton d'accès HTTP (lecture seule sauf --write), affiché une fois ; le limiter
                                     à certains outils, réseaux ou discussions demande MCP Pro
                                     --files : peut envoyer des fichiers de cet ordinateur par leur chemin ; --incoming : pour
                                     les flux lancés par des messages reçus (n8n…) : jamais d'appel, de diffusion ni de suppression
  mosaik-mcp token list | revoke <name> | audit [n]   les jetons ; qui a fait quoi en HTTP (audit : MCP Pro)
  mosaik-mcp http [addr] [--insecure-public]   le MCP en HTTP sur /mcp (MCP Pro) et l'API REST sur /v1
                                     (MCP Agent) ; 10 déclenchements d'essai en tout avec Free. Par défaut 127.0.0.1:8765 ;
                                     toute autre adresse seulement avec --insecure-public (HTTP simple : mettez votre propre proxy HTTPS devant)
  mosaik-mcp whisper install [tiny|base|small]   télécharger le modèle de transcription (base par défaut, 60 Mo ;
                                     vérifié par son SHA-256 ; toutes les offres ; Linux x64 et Windows x64)
  mosaik-mcp voice install [fr] [en]             une voix qui lit le texte à voix haute sur cet ordinateur (Linux ; piper,
                                     français et anglais, environ 165 Mo, vérifiés par SHA-256)
  mosaik-mcp whisper status          les modèles présents sur cet ordinateur
  mosaik-mcp skill install [dir]     installer la skill `mosaik` (par défaut : ~/.claude/skills)
  mosaik-mcp skill print [file]      afficher la skill (SKILL.md, scripting, workflows)
  mosaik-mcp connect [network] [--minutes 30] [--url https://…] | list | revoke <id>   un lien vers une page où connecter un compte (MCP Pro)
  mosaik-mcp webhook add <url> [types…] | list | remove|test|replay <id> les événements envoyés, signés, à votre serveur (MCP Agent)
  mosaik-mcp wake set '<command>' | show | test | off   une commande lancée quand un appel sonne (réveille un agent)
  mosaik-mcp openapi                    le document OpenAPI 3.1 de l'API REST

Options :
  --no-limits        aucune limite d'envoi pour cette exécution
  --tools <profile>  les outils donnés à l'IA, pour garder son contexte léger : read, reply, chat, calls, full (par défaut),
                     ou des noms d'outils (a,b,c) ; aussi MOSAIK_MCP_TOOLS, ou /mcp?tools=… en HTTP
  --data-dir <dir>   où le moteur garde ses données (par défaut : votre dossier de données / mosaik-mcp ; ou MOSAIK_MCP_DATA)
  --experimental     aussi Snapchat, TikTok, LinkedIn, Slack, RCS et SMS (bêta, désactivés par défaut ; ou MOSAIK_MCP_EXPERIMENTAL=1)

Langue : celle du système (anglais, français, allemand, espagnol, italien, portugais) ; MOSAIK_MCP_LANG=fr pour la choisir.
L'ajouter à Claude Code :  claude mcp add mosaik -- mosaik-mcp
Plus : https://github.com/kota-zo/Mosaik · Aide : https://discord.gg/Nzz67Vp6ZQ (collez le rapport de mosaik-mcp doctor --share)",
    // de
    "mosaik-mcp: dein WhatsApp, Instagram, Messenger, Telegram, Signal und Discord für KI-Agenten.

Verwendung:
  mosaik-mcp                         MCP-Server auf stdio (das starten KI-Apps)
  mosaik-mcp login <network> [method]  ein Konto in diesem Terminal verbinden (whatsapp, instagram, messenger, telegram, signal,
                                     discord)
  mosaik-mcp status                  deine Konten und ihr Zustand
  mosaik-mcp chats [network]         die neuesten Chats
  mosaik-mcp call <method> [json]    jede Methode der Engine, z. B. call set_muted '{\"room_id\":\"…\",\"until\":-1}'
  mosaik-mcp script <file|->         ein Rhai-Skript ausführen (MCP Agent; siehe `mosaik-mcp skill print scripting`)
  mosaik-mcp tool <tool> [json]      jedes MCP-Werkzeug nach Namen, z. B. tool list_chats '{\"unread_only\":true}'
  mosaik-mcp explore [path] [-q words]  der Baum von allem, was die Engine kann
  mosaik-mcp daemon                  die Konten für Skripte, die CLI und das Remote-MCP verbunden halten
  mosaik-mcp daemon install | uninstall | status   mit dem Computer starten (ein Hintergrunddienst)
  mosaik-mcp remote on | off | status | clients | revoke | approve   das Remote-MCP: ChatGPT, Claude im Web und auf dem Handy (MCP Pro)
  mosaik-mcp setup [--yes]           einrichten (einfach oder erweitert): fügt es deinen KI-Apps hinzu, verbindet ein Netzwerk
  mosaik-mcp doctor [--share]        alles prüfen (Konten, Stimmen, Tarif, verbleibende Tests, Limits) und Client-Konfigurationen ausgeben
  mosaik-mcp upgrade [pro|agent] [monthly|yearly]   MCP Pro oder MCP Agent (7 Tage gratis): Zahlung auf der Stripe-Seite,
                                     der Tarif wird hier automatisch aktiviert
  mosaik-mcp account                 dein Abo: Tarif, Verlängerung, Preis, Kündigung, Geräte und der Lizenzschlüssel
                                     für die Mosaik-App (Mosaik App Premium inklusive); auch `mosaik-mcp plan`
  mosaik-mcp manage                  dein Abo bei Stripe: Karte ändern, kündigen, Rechnungen
  mosaik-mcp activate <key>          einen Lizenzschlüssel hinzufügen, den du schon hast (z. B. auf einem anderen Computer)
  mosaik-mcp panic [why]             alles, was sendet, sofort stoppen (Nachrichten, Anrufe, Automationen…)
  mosaik-mcp resume                  das Senden wieder einschalten
  mosaik-mcp limits [show|set <network|global> messages_per_hour=N …|set calls max_minutes=5 silence_seconds=20|set confirm auto|strict|off|reset [network]|off|on]
                                     Sendelimits pro Netzwerk und Konto (Standard: WhatsApp und ähnliche 120/h 500/Tag,
                                     Instagram, Snapchat, TikTok 60/h 200/Tag)
  mosaik-mcp token create <name> [--write] [--tools a,b] [--networks whatsapp,…] [--chats id,…] [--files] [--incoming [--allow post,files]]
                                     ein HTTP-Zugriffstoken (nur lesen, außer mit --write), wird einmal angezeigt; die Beschränkung
                                     auf bestimmte Werkzeuge, Netzwerke oder Chats braucht MCP Pro
                                     --files: darf Dateien dieses Computers über ihren Pfad senden; --incoming: für Abläufe,
                                     die eingehende Nachrichten starten (n8n…): nie ein Anruf, ein Rundversand oder ein Löschen
  mosaik-mcp token list | revoke <name> | audit [n]   die Tokens; wer was über HTTP getan hat (Audit: MCP Pro)
  mosaik-mcp http [addr] [--insecure-public]   der MCP über HTTP unter /mcp (MCP Pro) und die REST-API unter /v1
                                     (MCP Agent); mit Free insgesamt 10 Testläufe. Standard 127.0.0.1:8765; jede andere Adresse
                                     nur mit --insecure-public (reines HTTP: setze deinen eigenen HTTPS-Proxy davor)
  mosaik-mcp whisper install [tiny|base|small]   das Spracherkennungsmodell herunterladen (Standard base, 60 MB;
                                     per SHA-256 geprüft; alle Tarife; Linux x64 und Windows x64)
  mosaik-mcp voice install [fr] [en]             eine Stimme, die auf diesem Computer Text vorliest (Linux; piper,
                                     Französisch und Englisch, etwa 165 MB, per SHA-256 geprüft)
  mosaik-mcp whisper status          die Modelle auf diesem Computer
  mosaik-mcp skill install [dir]     den Skill `mosaik` installieren (Standard: ~/.claude/skills)
  mosaik-mcp skill print [file]      den Skill ausgeben (SKILL.md, scripting, workflows)
  mosaik-mcp connect [network] [--minutes 30] [--url https://…] | list | revoke <id>   ein Link zu einer Seite, auf der jemand ein Konto verbindet (MCP Pro)
  mosaik-mcp webhook add <url> [types…] | list | remove|test|replay <id> Ereignisse signiert an deinen Server (MCP Agent)
  mosaik-mcp wake set '<command>' | show | test | off   ein Befehl, wenn ein Anruf klingelt (weckt einen Agenten)
  mosaik-mcp openapi                    das OpenAPI-3.1-Dokument der REST-API

Optionen:
  --no-limits        keine Sendelimits für diesen Lauf
  --tools <profile>  die Werkzeuge der KI, damit ihr Kontext klein bleibt: read, reply, chat, calls, full (Standard),
                     oder Werkzeugnamen (a,b,c); auch MOSAIK_MCP_TOOLS, oder /mcp?tools=… über HTTP
  --data-dir <dir>   wo die Engine ihre Daten ablegt (Standard: dein Datenordner / mosaik-mcp; oder MOSAIK_MCP_DATA)
  --experimental     auch Snapchat, TikTok, LinkedIn, Slack, RCS und SMS (Beta, standardmäßig aus; oder MOSAIK_MCP_EXPERIMENTAL=1)

Sprache: die des Systems (Englisch, Französisch, Deutsch, Spanisch, Italienisch, Portugiesisch); MOSAIK_MCP_LANG=de zum Wählen.
Zu Claude Code hinzufügen:  claude mcp add mosaik -- mosaik-mcp
Mehr: https://github.com/kota-zo/Mosaik · Hilfe: https://discord.gg/Nzz67Vp6ZQ (füge den Bericht von mosaik-mcp doctor --share ein)",
    // es
    "mosaik-mcp: tu WhatsApp, Instagram, Messenger, Telegram, Signal y Discord para agentes de IA.

Uso:
  mosaik-mcp                         servidor MCP en stdio (lo que lanzan las apps de IA)
  mosaik-mcp login <network> [method]  conectar una cuenta en esta terminal (whatsapp, instagram, messenger, telegram, signal,
                                     discord)
  mosaik-mcp status                  tus cuentas y su estado
  mosaik-mcp chats [network]         los últimos chats
  mosaik-mcp call <method> [json]    cualquier método del motor, p. ej. call set_muted '{\"room_id\":\"…\",\"until\":-1}'
  mosaik-mcp script <file|->         ejecutar un script Rhai (MCP Agent; ver `mosaik-mcp skill print scripting`)
  mosaik-mcp tool <tool> [json]      cualquier herramienta MCP por su nombre, p. ej. tool list_chats '{\"unread_only\":true}'
  mosaik-mcp explore [path] [-q words]  el árbol de todo lo que puede hacer el motor
  mosaik-mcp daemon                  mantener las cuentas conectadas para scripts, la CLI y el MCP remoto
  mosaik-mcp daemon install | uninstall | status   iniciarlo con el ordenador (un servicio en segundo plano)
  mosaik-mcp remote on | off | status | clients | revoke | approve   el MCP remoto: ChatGPT, Claude en la web y el móvil (MCP Pro)
  mosaik-mcp setup [--yes]           configurarlo (simple o avanzado): lo añade a tus apps de IA, conecta una red
  mosaik-mcp doctor [--share]        comprobarlo todo (cuentas, voces, plan, pruebas restantes, límites) y mostrar las configs de clientes
  mosaik-mcp upgrade [pro|agent] [monthly|yearly]   MCP Pro o MCP Agent (7 días gratis): pago en la página de Stripe,
                                     el plan se activa aquí automáticamente
  mosaik-mcp account                 tu suscripción: plan, renovación, precio, cancelación, dispositivos y la clave de licencia
                                     para la app Mosaik (Mosaik App Premium incluido); también `mosaik-mcp plan`
  mosaik-mcp manage                  tu suscripción en Stripe: cambiar la tarjeta, cancelar, facturas
  mosaik-mcp activate <key>          añadir una clave de licencia que ya tienes (p. ej. en otro ordenador)
  mosaik-mcp panic [why]             detener de golpe todo lo que envía (mensajes, llamadas, automatizaciones…)
  mosaik-mcp resume                  reactivar los envíos
  mosaik-mcp limits [show|set <network|global> messages_per_hour=N …|set calls max_minutes=5 silence_seconds=20|set confirm auto|strict|off|reset [network]|off|on]
                                     límites de envío, por red y por cuenta (por defecto: WhatsApp y similares 120/h 500/día,
                                     Instagram, Snapchat, TikTok 60/h 200/día)
  mosaik-mcp token create <name> [--write] [--tools a,b] [--networks whatsapp,…] [--chats id,…] [--files] [--incoming [--allow post,files]]
                                     un token de acceso HTTP (solo lectura salvo con --write), se muestra una vez; limitarlo
                                     a ciertas herramientas, redes o chats requiere MCP Pro
                                     --files: puede enviar archivos de este ordenador por su ruta; --incoming: para flujos
                                     iniciados por mensajes recibidos (n8n…): nunca una llamada, una difusión ni un borrado
  mosaik-mcp token list | revoke <name> | audit [n]   los tokens; quién hizo qué por HTTP (auditoría: MCP Pro)
  mosaik-mcp http [addr] [--insecure-public]   el MCP por HTTP en /mcp (MCP Pro) y la API REST en /v1
                                     (MCP Agent); 10 ejecuciones de prueba en total con Free. Por defecto 127.0.0.1:8765; otra dirección
                                     solo con --insecure-public (HTTP sin cifrar: pon tu propio proxy HTTPS delante)
  mosaik-mcp whisper install [tiny|base|small]   descargar el modelo de voz a texto (base por defecto, 60 MB;
                                     verificado por su SHA-256; todos los planes; Linux x64 y Windows x64)
  mosaik-mcp voice install [fr] [en]             una voz que lee texto en voz alta en este ordenador (Linux; piper,
                                     francés e inglés, unos 165 MB, verificados por SHA-256)
  mosaik-mcp whisper status          los modelos en este ordenador
  mosaik-mcp skill install [dir]     instalar la skill `mosaik` (por defecto: ~/.claude/skills)
  mosaik-mcp skill print [file]      mostrar la skill (SKILL.md, scripting, workflows)
  mosaik-mcp connect [network] [--minutes 30] [--url https://…] | list | revoke <id>   un enlace a una página para conectar una cuenta (MCP Pro)
  mosaik-mcp webhook add <url> [types…] | list | remove|test|replay <id> los eventos enviados, firmados, a tu servidor (MCP Agent)
  mosaik-mcp wake set '<command>' | show | test | off   un comando cuando suena una llamada (despierta a un agente)
  mosaik-mcp openapi                    el documento OpenAPI 3.1 de la API REST

Opciones:
  --no-limits        sin límites de envío en esta ejecución
  --tools <profile>  las herramientas que recibe la IA, para mantener su contexto pequeño: read, reply, chat, calls, full (por defecto),
                     o nombres de herramientas (a,b,c); también MOSAIK_MCP_TOOLS, o /mcp?tools=… por HTTP
  --data-dir <dir>   dónde guarda el motor sus datos (por defecto: tu carpeta de datos / mosaik-mcp; o MOSAIK_MCP_DATA)
  --experimental     también Snapchat, TikTok, LinkedIn, Slack, RCS y SMS (beta, desactivados por defecto; o MOSAIK_MCP_EXPERIMENTAL=1)

Idioma: el del sistema (inglés, francés, alemán, español, italiano, portugués); MOSAIK_MCP_LANG=es para elegirlo.
Añadirlo a Claude Code:  claude mcp add mosaik -- mosaik-mcp
Más: https://github.com/kota-zo/Mosaik · Ayuda: https://discord.gg/Nzz67Vp6ZQ (pega el informe de mosaik-mcp doctor --share)",
    // it
    "mosaik-mcp: il tuo WhatsApp, Instagram, Messenger, Telegram, Signal e Discord per gli agenti IA.

Uso:
  mosaik-mcp                         server MCP su stdio (ciò che avviano le app di IA)
  mosaik-mcp login <network> [method]  collegare un account in questo terminale (whatsapp, instagram, messenger, telegram, signal,
                                     discord)
  mosaik-mcp status                  i tuoi account e il loro stato
  mosaik-mcp chats [network]         le chat più recenti
  mosaik-mcp call <method> [json]    qualsiasi metodo del motore, es. call set_muted '{\"room_id\":\"…\",\"until\":-1}'
  mosaik-mcp script <file|->         eseguire uno script Rhai (MCP Agent; vedi `mosaik-mcp skill print scripting`)
  mosaik-mcp tool <tool> [json]      qualsiasi strumento MCP per nome, es. tool list_chats '{\"unread_only\":true}'
  mosaik-mcp explore [path] [-q words]  l'albero di tutto ciò che il motore sa fare
  mosaik-mcp daemon                  tenere gli account collegati per gli script, la CLI e l'MCP remoto
  mosaik-mcp daemon install | uninstall | status   avviarlo con il computer (un servizio in background)
  mosaik-mcp remote on | off | status | clients | revoke | approve   l'MCP remoto: ChatGPT, Claude sul web e sul telefono (MCP Pro)
  mosaik-mcp setup [--yes]           configurarlo (semplice o avanzato): lo aggiunge alle tue app di IA, collega una rete
  mosaik-mcp doctor [--share]        controllare tutto (account, voci, piano, prove rimaste, limiti) e stampare le config dei client
  mosaik-mcp upgrade [pro|agent] [monthly|yearly]   MCP Pro o MCP Agent (7 giorni gratis): pagamento sulla pagina di Stripe,
                                     il piano si attiva qui automaticamente
  mosaik-mcp account                 il tuo abbonamento: piano, rinnovo, prezzo, disdetta, dispositivi e la chiave di licenza
                                     per l'app Mosaik (Mosaik App Premium incluso); anche `mosaik-mcp plan`
  mosaik-mcp manage                  il tuo abbonamento su Stripe: cambiare carta, disdire, fatture
  mosaik-mcp activate <key>          aggiungere una chiave di licenza che hai già (es. su un altro computer)
  mosaik-mcp panic [why]             fermare subito tutto ciò che invia (messaggi, chiamate, automazioni…)
  mosaik-mcp resume                  riattivare gli invii
  mosaik-mcp limits [show|set <network|global> messages_per_hour=N …|set calls max_minutes=5 silence_seconds=20|set confirm auto|strict|off|reset [network]|off|on]
                                     limiti di invio, per rete e per account (predefiniti: WhatsApp e simili 120/h 500/giorno,
                                     Instagram, Snapchat, TikTok 60/h 200/giorno)
  mosaik-mcp token create <name> [--write] [--tools a,b] [--networks whatsapp,…] [--chats id,…] [--files] [--incoming [--allow post,files]]
                                     un token di accesso HTTP (sola lettura salvo --write), mostrato una volta; limitarlo
                                     ad alcuni strumenti, reti o chat richiede MCP Pro
                                     --files: può inviare file di questo computer tramite il percorso; --incoming: per i flussi
                                     avviati da messaggi ricevuti (n8n…): mai una chiamata, una diffusione o un'eliminazione
  mosaik-mcp token list | revoke <name> | audit [n]   i token; chi ha fatto cosa via HTTP (audit: MCP Pro)
  mosaik-mcp http [addr] [--insecure-public]   il MCP via HTTP su /mcp (MCP Pro) e l'API REST su /v1
                                     (MCP Agent); 10 esecuzioni di prova in tutto con Free. Predefinito 127.0.0.1:8765; altri indirizzi
                                     solo con --insecure-public (HTTP in chiaro: metti davanti il tuo proxy HTTPS)
  mosaik-mcp whisper install [tiny|base|small]   scaricare il modello da voce a testo (predefinito base, 60 MB;
                                     verificato con il suo SHA-256; tutti i piani; Linux x64 e Windows x64)
  mosaik-mcp voice install [fr] [en]             una voce che legge il testo ad alta voce su questo computer (Linux; piper,
                                     francese e inglese, circa 165 MB, verificati con SHA-256)
  mosaik-mcp whisper status          i modelli su questo computer
  mosaik-mcp skill install [dir]     installare la skill `mosaik` (predefinito: ~/.claude/skills)
  mosaik-mcp skill print [file]      stampare la skill (SKILL.md, scripting, workflows)
  mosaik-mcp connect [network] [--minutes 30] [--url https://…] | list | revoke <id>   un link a una pagina per collegare un account (MCP Pro)
  mosaik-mcp webhook add <url> [types…] | list | remove|test|replay <id> gli eventi inviati, firmati, al tuo server (MCP Agent)
  mosaik-mcp wake set '<command>' | show | test | off   un comando quando squilla una chiamata (sveglia un agente)
  mosaik-mcp openapi                    il documento OpenAPI 3.1 dell'API REST

Opzioni:
  --no-limits        nessun limite di invio per questa esecuzione
  --tools <profile>  gli strumenti dati all'IA, per tenere piccolo il suo contesto: read, reply, chat, calls, full (predefinito),
                     o nomi di strumenti (a,b,c); anche MOSAIK_MCP_TOOLS, o /mcp?tools=… via HTTP
  --data-dir <dir>   dove il motore tiene i suoi dati (predefinito: la tua cartella dati / mosaik-mcp; o MOSAIK_MCP_DATA)
  --experimental     anche Snapchat, TikTok, LinkedIn, Slack, RCS e SMS (beta, disattivati per impostazione predefinita; o MOSAIK_MCP_EXPERIMENTAL=1)

Lingua: quella del sistema (inglese, francese, tedesco, spagnolo, italiano, portoghese); MOSAIK_MCP_LANG=it per sceglierla.
Aggiungerlo a Claude Code:  claude mcp add mosaik -- mosaik-mcp
Altro: https://github.com/kota-zo/Mosaik · Aiuto: https://discord.gg/Nzz67Vp6ZQ (incolla il rapporto di mosaik-mcp doctor --share)",
    // pt
    "mosaik-mcp: seu WhatsApp, Instagram, Messenger, Telegram, Signal e Discord para agentes de IA.

Uso:
  mosaik-mcp                         servidor MCP em stdio (o que os apps de IA iniciam)
  mosaik-mcp login <network> [method]  conectar uma conta neste terminal (whatsapp, instagram, messenger, telegram, signal,
                                     discord)
  mosaik-mcp status                  suas contas e o estado delas
  mosaik-mcp chats [network]         as conversas mais recentes
  mosaik-mcp call <method> [json]    qualquer método do motor, ex. call set_muted '{\"room_id\":\"…\",\"until\":-1}'
  mosaik-mcp script <file|->         executar um script Rhai (MCP Agent; veja `mosaik-mcp skill print scripting`)
  mosaik-mcp tool <tool> [json]      qualquer ferramenta MCP pelo nome, ex. tool list_chats '{\"unread_only\":true}'
  mosaik-mcp explore [path] [-q words]  a árvore de tudo o que o motor sabe fazer
  mosaik-mcp daemon                  manter as contas conectadas para scripts, a CLI e o MCP remoto
  mosaik-mcp daemon install | uninstall | status   iniciá-lo com o computador (um serviço em segundo plano)
  mosaik-mcp remote on | off | status | clients | revoke | approve   o MCP remoto: ChatGPT, Claude na web e no celular (MCP Pro)
  mosaik-mcp setup [--yes]           configurar (simples ou avançado): adiciona aos seus apps de IA, conecta uma rede
  mosaik-mcp doctor [--share]        verificar tudo (contas, vozes, plano, testes restantes, limites) e mostrar as configs dos clientes
  mosaik-mcp upgrade [pro|agent] [monthly|yearly]   MCP Pro ou MCP Agent (7 dias grátis): pagamento na página do Stripe,
                                     o plano é ativado aqui automaticamente
  mosaik-mcp account                 sua assinatura: plano, renovação, preço, cancelamento, dispositivos e a chave de licença
                                     para o app Mosaik (Mosaik App Premium incluído); também `mosaik-mcp plan`
  mosaik-mcp manage                  sua assinatura no Stripe: trocar o cartão, cancelar, faturas
  mosaik-mcp activate <key>          adicionar uma chave de licença que você já tem (ex. em outro computador)
  mosaik-mcp panic [why]             parar de uma vez tudo o que envia (mensagens, chamadas, automações…)
  mosaik-mcp resume                  reativar os envios
  mosaik-mcp limits [show|set <network|global> messages_per_hour=N …|set calls max_minutes=5 silence_seconds=20|set confirm auto|strict|off|reset [network]|off|on]
                                     limites de envio, por rede e por conta (padrão: WhatsApp e similares 120/h 500/dia,
                                     Instagram, Snapchat, TikTok 60/h 200/dia)
  mosaik-mcp token create <name> [--write] [--tools a,b] [--networks whatsapp,…] [--chats id,…] [--files] [--incoming [--allow post,files]]
                                     um token de acesso HTTP (somente leitura, exceto com --write), mostrado uma vez; limitá-lo
                                     a certas ferramentas, redes ou conversas requer MCP Pro
                                     --files: pode enviar arquivos deste computador pelo caminho; --incoming: para fluxos
                                     iniciados por mensagens recebidas (n8n…): nunca uma chamada, uma difusão ou uma exclusão
  mosaik-mcp token list | revoke <name> | audit [n]   os tokens; quem fez o quê via HTTP (auditoria: MCP Pro)
  mosaik-mcp http [addr] [--insecure-public]   o MCP via HTTP em /mcp (MCP Pro) e a API REST em /v1
                                     (MCP Agent); 10 execuções de teste no total com o Free. Padrão 127.0.0.1:8765; outro endereço
                                     só com --insecure-public (HTTP sem criptografia: coloque seu próprio proxy HTTPS na frente)
  mosaik-mcp whisper install [tiny|base|small]   baixar o modelo de voz para texto (padrão base, 60 MB;
                                     verificado pelo SHA-256; todos os planos; Linux x64 e Windows x64)
  mosaik-mcp voice install [fr] [en]             uma voz que lê texto em voz alta neste computador (Linux; piper,
                                     francês e inglês, cerca de 165 MB, verificados por SHA-256)
  mosaik-mcp whisper status          os modelos neste computador
  mosaik-mcp skill install [dir]     instalar a skill `mosaik` (padrão: ~/.claude/skills)
  mosaik-mcp skill print [file]      mostrar a skill (SKILL.md, scripting, workflows)
  mosaik-mcp connect [network] [--minutes 30] [--url https://…] | list | revoke <id>   um link para uma página onde conectar uma conta (MCP Pro)
  mosaik-mcp webhook add <url> [types…] | list | remove|test|replay <id> os eventos enviados, assinados, ao seu servidor (MCP Agent)
  mosaik-mcp wake set '<command>' | show | test | off   um comando quando uma chamada toca (acorda um agente)
  mosaik-mcp openapi                    o documento OpenAPI 3.1 da API REST

Opções:
  --no-limits        sem limites de envio nesta execução
  --tools <profile>  as ferramentas que a IA recebe, para manter o contexto dela pequeno: read, reply, chat, calls, full (padrão),
                     ou nomes de ferramentas (a,b,c); também MOSAIK_MCP_TOOLS, ou /mcp?tools=… via HTTP
  --data-dir <dir>   onde o motor guarda os dados (padrão: sua pasta de dados / mosaik-mcp; ou MOSAIK_MCP_DATA)
  --experimental     também Snapchat, TikTok, LinkedIn, Slack, RCS e SMS (beta, desativados por padrão; ou MOSAIK_MCP_EXPERIMENTAL=1)

Idioma: o do sistema (inglês, francês, alemão, espanhol, italiano, português); MOSAIK_MCP_LANG=pt para escolher.
Adicionar ao Claude Code:  claude mcp add mosaik -- mosaik-mcp
Mais: https://github.com/kota-zo/Mosaik · Ajuda: https://discord.gg/Nzz67Vp6ZQ (cole o relatório do mosaik-mcp doctor --share)",
];

/// English, then fr, de, es, it, pt. Short words first (units, yes), then by command.
#[rustfmt::skip]
const TABLE: &[(&str, [&str; 5])] = &[
    ("y", ["o", "j", "s", "s", "s"]),
    ("day", ["jour", "Tag", "día", "giorno", "dia"]),
    ("days", ["jours", "Tage", "días", "giorni", "dias"]),
    ("week", ["semaine", "Woche", "semana", "settimana", "semana"]),
    ("weeks", ["semaines", "Wochen", "semanas", "settimane", "semanas"]),
    ("month", ["mois", "Monat", "mes", "mese", "mês"]),
    ("months", ["mois", "Monate", "meses", "mesi", "meses"]),
    ("year", ["an", "Jahr", "año", "anno", "ano"]),
    ("years", ["ans", "Jahre", "años", "anni", "anos"]),
    ("every {} {}", ["tous les {} {}", "alle {} {}", "cada {} {}", "ogni {} {}", "a cada {} {}"]),

    // main.rs: options and commands
    ("--data-dir needs a folder.", ["--data-dir attend un dossier.", "--data-dir braucht einen Ordner.", "--data-dir necesita una carpeta.", "--data-dir richiede una cartella.", "--data-dir precisa de uma pasta."]),
    ("--tools needs a profile (read, reply, chat, calls, full) or tool names.", ["--tools attend un profil (read, reply, chat, calls, full) ou des noms d'outils.", "--tools braucht ein Profil (read, reply, chat, calls, full) oder Werkzeugnamen.", "--tools necesita un perfil (read, reply, chat, calls, full) o nombres de herramientas.", "--tools vuole un profilo (read, reply, chat, calls, full) o nomi di strumenti.", "--tools precisa de um perfil (read, reply, chat, calls, full) ou de nomes de ferramentas."]),
    ("Stopped: nothing will be sent (messages, calls, automations, broadcasts, scheduled messages), and any call the AI is on hangs up within a second. `mosaik-mcp resume` turns sending back on.",
     ["Arrêté : plus rien ne sera envoyé (messages, appels, automatisations, diffusions, messages programmés), et tout appel en cours de l'IA raccroche en moins d'une seconde. `mosaik-mcp resume` réactive les envois.",
      "Gestoppt: Es wird nichts mehr gesendet (Nachrichten, Anrufe, Automationen, Broadcasts, geplante Nachrichten), und jeder laufende Anruf der KI wird innerhalb einer Sekunde beendet. `mosaik-mcp resume` schaltet das Senden wieder ein.",
      "Detenido: ya no se enviará nada (mensajes, llamadas, automatizaciones, difusiones, mensajes programados), y cualquier llamada en curso de la IA se corta en menos de un segundo. `mosaik-mcp resume` reactiva los envíos.",
      "Fermato: non verrà più inviato nulla (messaggi, chiamate, automazioni, broadcast, messaggi programmati) e ogni chiamata in corso dell'IA viene chiusa entro un secondo. `mosaik-mcp resume` riattiva gli invii.",
      "Parado: nada mais será enviado (mensagens, chamadas, automações, transmissões, mensagens agendadas), e qualquer chamada em andamento da IA é encerrada em menos de um segundo. `mosaik-mcp resume` reativa os envios."]),
    ("Sending is back on. Scheduled messages missed by more than 10 minutes meanwhile aren't sent: ask your AI for the missed ones.", ["Les envois sont réactivés. Les messages programmés en retard de plus de 10 minutes ne partent pas : demandez à votre IA ceux qui ont été manqués.", "Das Senden ist wieder eingeschaltet. Geplante Nachrichten mit mehr als 10 Minuten Verspätung werden nicht gesendet: Frag deine KI nach den verpassten.", "Los envíos están reactivados. Los mensajes programados con más de 10 minutos de retraso no se envían: pide a tu IA los que se perdieron.", "Gli invii sono di nuovo attivi. I messaggi programmati in ritardo di oltre 10 minuti non partono: chiedi alla tua IA quelli mancati.", "Os envios foram reativados. As mensagens agendadas com mais de 10 minutos de atraso não são enviadas: peça à sua IA as que foram perdidas."]),
    ("Nothing was stopped.", ["Rien n'était arrêté.", "Es war nichts gestoppt.", "No había nada detenido.", "Nulla era stato fermato.", "Nada tinha sido interrompido."]),
    ("Unknown command {}.", ["Commande inconnue {}.", "Unbekannter Befehl {}.", "Comando desconocido {}.", "Comando sconosciuto {}.", "Comando desconhecido {}."]),
    ("The arguments must be a JSON object: {}", ["Les arguments doivent être un objet JSON : {}", "Die Argumente müssen ein JSON-Objekt sein: {}", "Los argumentos deben ser un objeto JSON: {}", "Gli argomenti devono essere un oggetto JSON: {}", "Os argumentos devem ser um objeto JSON: {}"]),
    ("Another mosaik-mcp is already running the engine on this data folder.", ["Un autre mosaik-mcp fait déjà tourner le moteur sur ce dossier de données.", "Ein anderes mosaik-mcp betreibt die Engine bereits auf diesem Datenordner.", "Otro mosaik-mcp ya está ejecutando el motor en esta carpeta de datos.", "Un altro mosaik-mcp sta già eseguendo il motore su questa cartella dati.", "Outro mosaik-mcp já está executando o motor nesta pasta de dados."]),
    ("mosaik-mcp daemon: the engine is running on {}; Ctrl+C to stop", ["mosaik-mcp daemon : le moteur tourne sur {} ; Ctrl+C pour arrêter", "mosaik-mcp daemon: Die Engine läuft auf {}; Strg+C zum Beenden", "mosaik-mcp daemon: el motor se ejecuta en {}; Ctrl+C para detenerlo", "mosaik-mcp daemon: il motore è in esecuzione su {}; Ctrl+C per fermarlo", "mosaik-mcp daemon: o motor está rodando em {}; Ctrl+C para parar"]),
    ("Your mosaik-mcp subscription", ["Votre abonnement mosaik-mcp", "Dein mosaik-mcp-Abo", "Tu suscripción a mosaik-mcp", "Il tuo abbonamento mosaik-mcp", "Sua assinatura do mosaik-mcp"]),
    ("Your subscription's Stripe page (card, cancellation, invoices) is open in your browser:\n  {}",
     ["La page Stripe de votre abonnement (carte, résiliation, factures) est ouverte dans votre navigateur :\n  {}",
      "Die Stripe-Seite deines Abos (Karte, Kündigung, Rechnungen) ist in deinem Browser geöffnet:\n  {}",
      "La página de Stripe de tu suscripción (tarjeta, cancelación, facturas) está abierta en tu navegador:\n  {}",
      "La pagina Stripe del tuo abbonamento (carta, disdetta, fatture) è aperta nel tuo browser:\n  {}",
      "A página do Stripe da sua assinatura (cartão, cancelamento, faturas) está aberta no seu navegador:\n  {}"]),
    ("Open this link in a browser to manage your subscription on Stripe (card, cancellation, invoices):\n  {}",
     ["Ouvrez ce lien dans un navigateur pour gérer votre abonnement chez Stripe (carte, résiliation, factures) :\n  {}",
      "Öffne diesen Link in einem Browser, um dein Abo bei Stripe zu verwalten (Karte, Kündigung, Rechnungen):\n  {}",
      "Abre este enlace en un navegador para gestionar tu suscripción en Stripe (tarjeta, cancelación, facturas):\n  {}",
      "Apri questo link in un browser per gestire il tuo abbonamento su Stripe (carta, disdetta, fatture):\n  {}",
      "Abra este link em um navegador para gerenciar sua assinatura no Stripe (cartão, cancelamento, faturas):\n  {}"]),
    ("Changes reach this computer within a minute (check with `mosaik-mcp account`).",
     ["Les changements arrivent sur cet ordinateur en moins d'une minute (vérifiez avec `mosaik-mcp account`).",
      "Änderungen kommen innerhalb einer Minute auf diesem Computer an (prüfe mit `mosaik-mcp account`).",
      "Los cambios llegan a este ordenador en menos de un minuto (compruébalo con `mosaik-mcp account`).",
      "Le modifiche arrivano su questo computer entro un minuto (controlla con `mosaik-mcp account`).",
      "As mudanças chegam a este computador em até um minuto (confira com `mosaik-mcp account`)."]),

    // main.rs: upgrade
    ("mosaik-mcp plans (this computer: {})", ["Offres mosaik-mcp (cet ordinateur : {})", "mosaik-mcp-Tarife (dieser Computer: {})", "Planes de mosaik-mcp (este ordenador: {})", "Piani mosaik-mcp (questo computer: {})", "Planos do mosaik-mcp (este computador: {})"]),
    ("A payment page for {} is already open. Open it again?", ["Une page de paiement pour {} est déjà ouverte. La rouvrir ?", "Eine Zahlungsseite für {} ist bereits offen. Erneut öffnen?", "Ya hay una página de pago abierta para {}. ¿Abrirla de nuevo?", "Una pagina di pagamento per {} è già aperta. Riaprirla?", "Já existe uma página de pagamento aberta para {}. Abrir de novo?"]),
    ("  Free       0 €: reading, search, media and local transcription with no limit on the 6 networks,\n             1 account per network; discovery pack: 15 trial sends, 3 trial calls of 90 s,\n             10 runs over HTTP / REST API",
     ["  Free       0 € : lecture, recherche, médias et transcription locale sans limite sur les 6 réseaux,\n             1 compte par réseau ; pack découverte : 15 envois d'essai, 3 appels d'essai de 90 s,\n             10 déclenchements par HTTP / API REST",
      "  Free       0 €: Lesen, Suche, Medien und lokale Transkription ohne Limit in den 6 Netzwerken,\n             1 Konto pro Netzwerk; Startpaket: 15 Test-Nachrichten, 3 Testanrufe von je 90 s,\n             10 Läufe über HTTP / REST-API",
      "  Free       0 €: lectura, búsqueda, multimedia y transcripción local sin límite en las 6 redes,\n             1 cuenta por red; pack de descubrimiento: 15 envíos de prueba, 3 llamadas de prueba de 90 s,\n             10 ejecuciones por HTTP / API REST",
      "  Free       0 €: lettura, ricerca, media e trascrizione locale senza limiti sulle 6 reti,\n             1 account per rete; pacchetto di prova: 15 invii di prova, 3 chiamate di prova da 90 s,\n             10 esecuzioni via HTTP / API REST",
      "  Free       0 €: leitura, busca, mídia e transcrição local sem limite nas 6 redes,\n             1 conta por rede; pacote de descoberta: 15 envios de teste, 3 chamadas de teste de 90 s,\n             10 execuções via HTTP / API REST"]),
    ("  MCP Pro    12 €/month or 120 €/year: everything that sends or changes something on the 6 networks,\n             3 accounts per network, Ghost Mode, scheduled messages, voice notes, the MCP over HTTP,\n             scoped tokens, audit log",
     ["  MCP Pro    12 €/mois ou 120 €/an : tout ce qui envoie ou modifie quelque chose sur les 6 réseaux,\n             3 comptes par réseau, mode fantôme, messages programmés, messages vocaux, le MCP en HTTP,\n             jetons limités, journal d'audit",
      "  MCP Pro    12 €/Monat oder 120 €/Jahr: alles, was in den 6 Netzwerken sendet oder etwas ändert,\n             3 Konten pro Netzwerk, Geistermodus, geplante Nachrichten, Sprachnachrichten, der MCP über HTTP,\n             beschränkte Tokens, Audit-Log",
      "  MCP Pro    12 €/mes o 120 €/año: todo lo que envía o cambia algo en las 6 redes,\n             3 cuentas por red, modo fantasma, mensajes programados, notas de voz, el MCP por HTTP,\n             tokens limitados, registro de auditoría",
      "  MCP Pro    12 €/mese o 120 €/anno: tutto ciò che invia o modifica qualcosa sulle 6 reti,\n             3 account per rete, modalità fantasma, messaggi programmati, messaggi vocali, il MCP via HTTP,\n             token limitati, registro di audit",
      "  MCP Pro    12 €/mês ou 120 €/ano: tudo o que envia ou altera algo nas 6 redes,\n             3 contas por rede, modo fantasma, mensagens agendadas, mensagens de voz, o MCP via HTTP,\n             tokens limitados, registro de auditoria"]),
    ("  MCP Agent  25 €/month or 240 €/year: MCP Pro + unlimited accounts, calls, automations that run,\n             webhooks (n8n, Make, Zapier), broadcasts, the REST API, Rhai scripts",
     ["  MCP Agent  25 €/mois ou 240 €/an : MCP Pro + comptes illimités, appels, automatisations qui s'exécutent,\n             webhooks (n8n, Make, Zapier), diffusions, l'API REST, scripts Rhai",
      "  MCP Agent  25 €/Monat oder 240 €/Jahr: MCP Pro + unbegrenzte Konten, Anrufe, laufende Automationen,\n             Webhooks (n8n, Make, Zapier), Broadcasts, die REST-API, Rhai-Skripte",
      "  MCP Agent  25 €/mes o 240 €/año: MCP Pro + cuentas ilimitadas, llamadas, automatizaciones activas,\n             webhooks (n8n, Make, Zapier), difusiones, la API REST, scripts Rhai",
      "  MCP Agent  25 €/mese o 240 €/anno: MCP Pro + account illimitati, chiamate, automazioni attive,\n             webhook (n8n, Make, Zapier), broadcast, l'API REST, script Rhai",
      "  MCP Agent  25 €/mês ou 240 €/ano: MCP Pro + contas ilimitadas, chamadas, automações ativas,\n             webhooks (n8n, Make, Zapier), transmissões, a API REST, scripts Rhai"]),
    ("  Both: 7 days free (once per customer), cancel any time; Mosaik App Premium included.",
     ["  Les deux : 7 jours gratuits (une fois par client), résiliables à tout moment ; Mosaik App Premium inclus.",
      "  Beide: 7 Tage gratis (einmal pro Kunde), jederzeit kündbar; Mosaik App Premium inklusive.",
      "  Ambos: 7 días gratis (una vez por cliente), cancela cuando quieras; Mosaik App Premium incluido.",
      "  Entrambi: 7 giorni gratis (una volta per cliente), disdici quando vuoi; Mosaik App Premium incluso.",
      "  Ambos: 7 dias grátis (uma vez por cliente), cancele quando quiser; Mosaik App Premium incluído."]),
    ("Live prices are unavailable. Stripe shows the final price before you confirm.", ["Les tarifs ne sont pas disponibles. Stripe affiche le prix final avant confirmation.", "Aktuelle Preise sind nicht verfügbar. Stripe zeigt den Endpreis vor der Bestätigung.", "Los precios actuales no están disponibles. Stripe muestra el precio final antes de confirmar.", "I prezzi attuali non sono disponibili. Stripe mostra il prezzo finale prima della conferma.", "Os preços atuais não estão disponíveis. A Stripe mostra o preço final antes da confirmação."]),
    ("Mosaik App Premium is included with both paid MCP plans.", ["Mosaik App Premium est inclus dans les deux offres MCP payantes.", "Mosaik App Premium ist in beiden kostenpflichtigen MCP-Tarifen enthalten.", "Mosaik App Premium está incluido en ambos planes MCP de pago.", "Mosaik App Premium è incluso in entrambi i piani MCP a pagamento.", "Mosaik App Premium está incluído em ambos os planos MCP pagos."]),
    ("Offer:", ["Offre :", "Angebot:", "Oferta:", "Offerta:", "Oferta:"]),
    ("Which plan? [1] MCP Pro  [2] MCP Agent  (Enter: 1, q: quit)", ["Quelle offre ? [1] MCP Pro  [2] MCP Agent  (Entrée : 1, q : quitter)", "Welcher Tarif? [1] MCP Pro  [2] MCP Agent  (Enter: 1, q: beenden)", "¿Qué plan? [1] MCP Pro  [2] MCP Agent  (Intro: 1, q: salir)", "Quale piano? [1] MCP Pro  [2] MCP Agent  (Invio: 1, q: esci)", "Qual plano? [1] MCP Pro  [2] MCP Agent  (Enter: 1, q: sair)"]),
    ("Monthly or yearly? [m/y] (Enter: m)", ["Mensuel ou annuel ? [m/a] (Entrée : m)", "Monatlich oder jährlich? [m/j] (Enter: m)", "¿Mensual o anual? [m/a] (Intro: m)", "Mensile o annuale? [m/a] (Invio: m)", "Mensal ou anual? [m/a] (Enter: m)"]),
    ("No payment page right now.", ["Pas de page de paiement pour le moment.", "Gerade keine Zahlungsseite.", "No hay página de pago ahora mismo.", "Nessuna pagina di pagamento al momento.", "Nenhuma página de pagamento no momento."]),
    ("Offline? Try again once you're connected: mosaik-mcp upgrade.", ["Hors ligne ? Réessayez une fois connecté : mosaik-mcp upgrade.", "Offline? Versuche es erneut, sobald du verbunden bist: mosaik-mcp upgrade.", "¿Sin conexión? Inténtalo de nuevo cuando estés conectado: mosaik-mcp upgrade.", "Offline? Riprova quando sei connesso: mosaik-mcp upgrade.", "Sem conexão? Tente de novo quando estiver conectado: mosaik-mcp upgrade."]),
    ("Stripe's payment page for {} is open in your browser:\n  {}", ["La page de paiement Stripe pour {} est ouverte dans votre navigateur :\n  {}", "Die Stripe-Zahlungsseite für {} ist in deinem Browser geöffnet:\n  {}", "La página de pago de Stripe para {} está abierta en tu navegador:\n  {}", "La pagina di pagamento Stripe per {} è aperta nel tuo browser:\n  {}", "A página de pagamento do Stripe para {} está aberta no seu navegador:\n  {}"]),
    ("Open this link in a browser to pay for {} (no browser here):\n  {}", ["Ouvrez ce lien dans un navigateur pour payer {} (pas de navigateur ici) :\n  {}", "Öffne diesen Link in einem Browser, um {} zu bezahlen (hier gibt es keinen Browser):\n  {}", "Abre este enlace en un navegador para pagar {} (aquí no hay navegador):\n  {}", "Apri questo link in un browser per pagare {} (qui non c'è un browser):\n  {}", "Abra este link em um navegador para pagar {} (não há navegador aqui):\n  {}"]),
    ("Waiting for your payment… The plan activates here automatically.", ["En attente de votre paiement… L'offre s'active ici d'elle-même.", "Warte auf deine Zahlung… Der Tarif wird hier automatisch aktiviert.", "Esperando tu pago… El plan se activa aquí automáticamente.", "In attesa del pagamento… Il piano si attiva qui automaticamente.", "Aguardando seu pagamento… O plano é ativado aqui automaticamente."]),
    ("(Enter: stop waiting, the page stays valid; c then Enter: cancel the payment page)", ["(Entrée : arrêter d'attendre, la page reste valable ; a puis Entrée : annuler la page de paiement)", "(Enter: nicht mehr warten, die Seite bleibt gültig; a und Enter: Zahlungsseite abbrechen)", "(Intro: dejar de esperar, la página sigue siendo válida; c e Intro: cancelar la página de pago)", "(Invio: smetti di aspettare, la pagina resta valida; a e Invio: annulla la pagina di pagamento)", "(Enter: parar de esperar, a página continua válida; c e Enter: cancelar a página de pagamento)"]),
    ("c", ["a", "a", "c", "a", "c"]),
    ("No payment page was waiting any more (it may have been paid or closed elsewhere): mosaik-mcp account shows the plan here.", ["Plus aucune page de paiement n'attendait (elle a peut-être été payée ou fermée ailleurs) : mosaik-mcp account montre l'offre ici.", "Keine Zahlungsseite wartete mehr (sie wurde vielleicht bezahlt oder anderswo geschlossen): mosaik-mcp account zeigt den Tarif hier.", "Ya no había ninguna página de pago esperando (quizá se pagó o se cerró en otro sitio): mosaik-mcp account muestra el plan aquí.", "Nessuna pagina di pagamento era più in attesa (forse è stata pagata o chiusa altrove): mosaik-mcp account mostra il piano qui.", "Já não havia nenhuma página de pagamento à espera (talvez tenha sido paga ou fechada noutro lado): mosaik-mcp account mostra o plano aqui."]),
    ("Unknown choice {}: mosaik-mcp upgrade [pro|agent] [monthly|yearly]", ["Choix inconnu {} : mosaik-mcp upgrade [pro|agent] [monthly|yearly]", "Unbekannte Wahl {}: mosaik-mcp upgrade [pro|agent] [monthly|yearly]", "Opción desconocida {}: mosaik-mcp upgrade [pro|agent] [monthly|yearly]", "Scelta sconosciuta {}: mosaik-mcp upgrade [pro|agent] [monthly|yearly]", "Escolha desconhecida {}: mosaik-mcp upgrade [pro|agent] [monthly|yearly]"]),
    ("A plan is already paid here: Stripe's page changes it to {} (one subscription; Stripe shows the price difference and asks to confirm; no new free trial).", ["Une offre est déjà payée ici : la page Stripe la change pour {} (un seul abonnement ; Stripe montre la différence de prix et demande de confirmer ; pas de nouvel essai gratuit).", "Hier ist schon ein Tarif bezahlt: Stripes Seite ändert ihn zu {} (ein Abo; Stripe zeigt den Preisunterschied und bittet um Bestätigung; keine neue Testphase).", "Ya hay un plan pagado aquí: la página de Stripe lo cambia a {} (una suscripción; Stripe muestra la diferencia de precio y pide confirmar; sin nueva prueba gratis).", "Qui c'è già un piano pagato: la pagina di Stripe lo cambia in {} (un solo abbonamento; Stripe mostra la differenza di prezzo e chiede conferma; nessuna nuova prova gratuita).", "Já há um plano pago aqui: a página do Stripe muda-o para {} (uma subscrição; o Stripe mostra a diferença de preço e pede confirmação; sem novo teste grátis)."]),
    ("Open this link in a browser:", ["Ouvrez ce lien dans un navigateur :", "Öffne diesen Link in einem Browser:", "Abre este enlace en un navegador:", "Apri questo link in un browser:", "Abra este link num navegador:"]),
    ("Once confirmed there, the new plan shows here within a minute: mosaik-mcp account.", ["Une fois confirmée là-bas, la nouvelle offre apparaît ici en moins d'une minute : mosaik-mcp account.", "Sobald dort bestätigt, erscheint der neue Tarif hier innerhalb einer Minute: mosaik-mcp account.", "Una vez confirmado allí, el nuevo plan aparece aquí en menos de un minuto: mosaik-mcp account.", "Una volta confermato lì, il nuovo piano appare qui entro un minuto: mosaik-mcp account.", "Depois de confirmado lá, o novo plano aparece aqui em menos de um minuto: mosaik-mcp account."]),
    ("Cancelled: nothing was paid. mosaik-mcp upgrade opens a new page.", ["Annulé : rien n'a été payé. mosaik-mcp upgrade ouvre une nouvelle page.", "Abgebrochen: Es wurde nichts bezahlt. mosaik-mcp upgrade öffnet eine neue Seite.", "Cancelado: no se ha pagado nada. mosaik-mcp upgrade abre una página nueva.", "Annullato: non è stato pagato nulla. mosaik-mcp upgrade apre una nuova pagina.", "Cancelado: nada foi pago. mosaik-mcp upgrade abre uma nova página."]),
    ("Stopped waiting. If you pay, the plan still activates (while an AI app using mosaik-mcp or `mosaik-mcp daemon` is running, or at the next `mosaik-mcp upgrade`).",
     ["Attente arrêtée. Si vous payez, l'offre s'active quand même (tant qu'une appli d'IA qui utilise mosaik-mcp ou `mosaik-mcp daemon` tourne, ou au prochain `mosaik-mcp upgrade`).",
      "Warten beendet. Wenn du bezahlst, wird der Tarif trotzdem aktiviert (solange eine KI-App mit mosaik-mcp oder `mosaik-mcp daemon` läuft, oder beim nächsten `mosaik-mcp upgrade`).",
      "Has dejado de esperar. Si pagas, el plan se activa igualmente (mientras una app de IA que usa mosaik-mcp o `mosaik-mcp daemon` esté en marcha, o en el próximo `mosaik-mcp upgrade`).",
      "Attesa interrotta. Se paghi, il piano si attiva comunque (mentre un'app di IA che usa mosaik-mcp o `mosaik-mcp daemon` è in esecuzione, o al prossimo `mosaik-mcp upgrade`).",
      "Espera interrompida. Se você pagar, o plano é ativado mesmo assim (enquanto um app de IA que usa o mosaik-mcp ou o `mosaik-mcp daemon` estiver rodando, ou no próximo `mosaik-mcp upgrade`)."]),
    ("{} is active on this computer. Mosaik App Premium is included: `mosaik-mcp account` shows the licence key to paste into the app.",
     ["{} est actif sur cet ordinateur. Mosaik App Premium est inclus : `mosaik-mcp account` affiche la clé de licence à coller dans l'appli.",
      "{} ist auf diesem Computer aktiv. Mosaik App Premium ist inklusive: `mosaik-mcp account` zeigt den Lizenzschlüssel, den du in die App einfügst.",
      "{} está activo en este ordenador. Mosaik App Premium está incluido: `mosaik-mcp account` muestra la clave de licencia para pegar en la app.",
      "{} è attivo su questo computer. Mosaik App Premium è incluso: `mosaik-mcp account` mostra la chiave di licenza da incollare nell'app.",
      "{} está ativo neste computador. O Mosaik App Premium está incluído: `mosaik-mcp account` mostra a chave de licença para colar no app."]),
    ("Your plan", ["Votre offre", "Dein Tarif", "Tu plan", "Il tuo piano", "Seu plano"]),
    ("The payment page expired without a payment. mosaik-mcp upgrade opens a new one.", ["La page de paiement a expiré sans paiement. mosaik-mcp upgrade en ouvre une nouvelle.", "Die Zahlungsseite ist ohne Zahlung abgelaufen. mosaik-mcp upgrade öffnet eine neue.", "La página de pago caducó sin ningún pago. mosaik-mcp upgrade abre una nueva.", "La pagina di pagamento è scaduta senza pagamento. mosaik-mcp upgrade ne apre una nuova.", "A página de pagamento expirou sem pagamento. mosaik-mcp upgrade abre uma nova."]),
    ("The payment page was closed: nothing was paid.", ["La page de paiement a été fermée : rien n'a été payé.", "Die Zahlungsseite wurde geschlossen: Es wurde nichts bezahlt.", "La página de pago se cerró: no se ha pagado nada.", "La pagina di pagamento è stata chiusa: non è stato pagato nulla.", "A página de pagamento foi fechada: nada foi pago."]),
    ("The purchase stopped.", ["L'achat s'est arrêté.", "Der Kauf wurde abgebrochen.", "La compra se detuvo.", "L'acquisto si è interrotto.", "A compra foi interrompida."]),
    ("(offline: the licence server can't be reached; still waiting, and it will pick up once you're back online)", ["(hors ligne : le serveur de licences est injoignable ; l'attente continue et reprendra dès le retour de la connexion)", "(offline: Der Lizenzserver ist nicht erreichbar; es wird weiter gewartet, und es geht weiter, sobald du wieder online bist)", "(sin conexión: no se puede contactar con el servidor de licencias; se sigue esperando y continuará cuando vuelvas a estar en línea)", "(offline: il server delle licenze non è raggiungibile; l'attesa continua e riprenderà quando tornerai online)", "(sem conexão: o servidor de licenças está inacessível; a espera continua e retoma assim que você voltar a ficar online)"]),
    ("No payment after 45 minutes. The page stays valid for 24 hours: `mosaik-mcp upgrade` opens it again.", ["Aucun paiement après 45 minutes. La page reste valable 24 heures : `mosaik-mcp upgrade` la rouvre.", "Keine Zahlung nach 45 Minuten. Die Seite bleibt 24 Stunden gültig: `mosaik-mcp upgrade` öffnet sie wieder.", "Ningún pago tras 45 minutos. La página sigue siendo válida 24 horas: `mosaik-mcp upgrade` la vuelve a abrir.", "Nessun pagamento dopo 45 minuti. La pagina resta valida 24 ore: `mosaik-mcp upgrade` la riapre.", "Nenhum pagamento após 45 minutos. A página continua válida por 24 horas: `mosaik-mcp upgrade` a abre de novo."]),

    // main.rs: whisper
    ("No speech-to-text model yet: mosaik-mcp whisper install base (60 MB).", ["Pas encore de modèle de transcription : mosaik-mcp whisper install base (60 Mo).", "Noch kein Spracherkennungsmodell: mosaik-mcp whisper install base (60 MB).", "Aún no hay modelo de voz a texto: mosaik-mcp whisper install base (60 MB).", "Ancora nessun modello da voce a testo: mosaik-mcp whisper install base (60 MB).", "Ainda não há modelo de voz para texto: mosaik-mcp whisper install base (60 MB)."]),
    ("Installed: {}. In use: {}.", ["Installés : {}. Utilisé : {}.", "Installiert: {}. In Verwendung: {}.", "Instalados: {}. En uso: {}.", "Installati: {}. In uso: {}.", "Instalados: {}. Em uso: {}."]),
    ("Downloading the {} model ({} MB) into {}…", ["Téléchargement du modèle {} ({} Mo) dans {}…", "Lade das Modell {} ({} MB) nach {} herunter…", "Descargando el modelo {} ({} MB) en {}…", "Download del modello {} ({} MB) in {}…", "Baixando o modelo {} ({} MB) em {}…"]),
    ("Installed and checked (SHA-256): {}", ["Installé et vérifié (SHA-256) : {}", "Installiert und geprüft (SHA-256): {}", "Instalado y verificado (SHA-256): {}", "Installato e verificato (SHA-256): {}", "Instalado e verificado (SHA-256): {}"]),

    // main.rs: limits and tokens
    ("{}: expected key=value", ["{} : attendu clé=valeur", "{}: erwartet Schlüssel=Wert", "{}: se esperaba clave=valor", "{}: atteso chiave=valore", "{}: esperado chave=valor"]),
    ("{}: not a number", ["{} : pas un nombre", "{}: keine Zahl", "{}: no es un número", "{}: non è un numero", "{}: não é um número"]),
    ("Unknown limit {}.", ["Limite inconnue {}.", "Unbekanntes Limit {}.", "Límite desconocido {}.", "Limite sconosciuto {}.", "Limite desconhecido {}."]),
    ("{} needs a value (a comma-separated list).", ["{} attend une valeur (une liste séparée par des virgules).", "{} braucht einen Wert (eine durch Kommas getrennte Liste).", "{} necesita un valor (una lista separada por comas).", "{} richiede un valore (un elenco separato da virgole).", "{} precisa de um valor (uma lista separada por vírgulas)."]),
    ("Unknown tool {}.", ["Outil inconnu {}.", "Unbekanntes Werkzeug {}.", "Herramienta desconocida {}.", "Strumento sconosciuto {}.", "Ferramenta desconhecida {}."]),
    ("--allow: {} isn't one of post, files, settings, automations.", ["--allow : {} ne fait pas partie de post, files, settings, automations.", "--allow: {} gehört nicht zu post, files, settings, automations.", "--allow: {} no es uno de post, files, settings, automations.", "--allow: {} non è uno tra post, files, settings, automations.", "--allow: {} não é um de post, files, settings, automations."]),
    ("  access token: in {} (or MOSAIK_MCP_TOKEN)", ["  jeton d'accès : dans {} (ou MOSAIK_MCP_TOKEN)", "  Zugangstoken: in {} (oder MOSAIK_MCP_TOKEN)", "  token de acceso: en {} (o MOSAIK_MCP_TOKEN)", "  token di accesso: in {} (o MOSAIK_MCP_TOKEN)", "  token de acesso: em {} (ou MOSAIK_MCP_TOKEN)"]),
    ("  read-only token (search and read, nothing sent): in {} (or MOSAIK_MCP_READ_TOKEN)", ["  jeton en lecture seule (recherche et lecture, rien n'est envoyé) : dans {} (ou MOSAIK_MCP_READ_TOKEN)", "  Nur-Lese-Token (suchen und lesen, nichts wird gesendet): in {} (oder MOSAIK_MCP_READ_TOKEN)", "  token de solo lectura (buscar y leer, no se envía nada): en {} (o MOSAIK_MCP_READ_TOKEN)", "  token di sola lettura (cerca e leggi, nulla viene inviato): in {} (o MOSAIK_MCP_READ_TOKEN)", "  token só de leitura (pesquisar e ler, nada é enviado): em {} (ou MOSAIK_MCP_READ_TOKEN)"]),
    ("Let the AI answer this call? It will speak and listen as your assistant.", ["Laisser l'IA répondre à cet appel ? Elle parlera et écoutera en tant que votre assistant.", "Die KI diesen Anruf annehmen lassen? Sie spricht und hört als dein Assistent.", "¿Dejar que la IA conteste esta llamada? Hablará y escuchará como tu asistente.", "Lasciare che l'IA risponda a questa chiamata? Parlerà e ascolterà come tuo assistente.", "Deixar a IA atender esta chamada? Ela vai falar e ouvir como seu assistente."]),
    ("The payment page couldn't be confirmed closed: it may still be paid. Try again in a moment (mosaik-mcp upgrade, then c).", ["La fermeture de la page de paiement n'a pas pu être confirmée : elle peut encore être payée. Réessayez dans un instant (mosaik-mcp upgrade, puis c).", "Das Schließen der Zahlungsseite konnte nicht bestätigt werden: Sie kann noch bezahlt werden. Versuch es gleich noch einmal (mosaik-mcp upgrade, dann c).", "No se pudo confirmar el cierre de la página de pago: aún puede pagarse. Inténtalo de nuevo en un momento (mosaik-mcp upgrade, luego c).", "Non è stato possibile confermare la chiusura della pagina di pagamento: può ancora essere pagata. Riprova tra un momento (mosaik-mcp upgrade, poi c).", "Não foi possível confirmar o fechamento da página de pagamento: ela ainda pode ser paga. Tente de novo em instantes (mosaik-mcp upgrade, depois c)."]),
    ("payment failed and cancelled: ends on {}; the amount already due is still owed (update the card on the Stripe page: mosaik-mcp manage)", ["paiement échoué et résilié : se termine le {} ; le montant déjà dû reste à régler (mettez à jour la carte sur la page Stripe : mosaik-mcp manage)", "Zahlung fehlgeschlagen und gekündigt: endet am {}; der bereits fällige Betrag ist weiterhin offen (aktualisiere die Karte auf der Stripe-Seite: mosaik-mcp manage)", "pago fallido y cancelado: termina el {}; el importe ya vencido sigue pendiente (actualiza la tarjeta en la página de Stripe: mosaik-mcp manage)", "pagamento non riuscito e annullato: termina il {}; l'importo già dovuto resta da pagare (aggiorna la carta sulla pagina Stripe: mosaik-mcp manage)", "pagamento falhou e cancelado: termina em {}; o valor já devido continua em aberto (atualize o cartão na página do Stripe: mosaik-mcp manage)"]),
    ("Nothing was charged: this card or email already had the free trial, so that subscription was stopped. mosaik-mcp upgrade opens a page without the trial, its price shown before you pay.", ["Rien n'a été débité : cette carte ou cette adresse e-mail a déjà eu l'essai gratuit, cet abonnement a donc été arrêté. mosaik-mcp upgrade ouvre une page sans essai, avec le prix affiché avant de payer.", "Es wurde nichts abgebucht: Diese Karte oder E-Mail-Adresse hatte den kostenlosen Test schon, daher wurde dieses Abo beendet. mosaik-mcp upgrade öffnet eine Seite ohne Test, der Preis wird vor dem Bezahlen angezeigt.", "No se ha cobrado nada: esta tarjeta o este correo ya tuvieron la prueba gratis, así que esa suscripción se detuvo. mosaik-mcp upgrade abre una página sin prueba, con el precio mostrado antes de pagar.", "Non è stato addebitato nulla: questa carta o questa e-mail ha già avuto la prova gratuita, quindi l'abbonamento è stato fermato. mosaik-mcp upgrade apre una pagina senza prova, con il prezzo mostrato prima di pagare.", "Nada foi cobrado: este cartão ou e-mail já teve o teste grátis, então essa assinatura foi interrompida. mosaik-mcp upgrade abre uma página sem teste, com o preço mostrado antes de pagar."]),
    ("Voice that reads text here: {}.", ["Voix qui lit le texte ici : {}.", "Stimme, die hier Text vorliest: {}.", "Voz que lee el texto aquí: {}.", "Voce che legge il testo qui: {}.", "Voz que lê o texto aqui: {}."]),
    ("No voice reads text on this computer yet: mosaik-mcp voice install (French and English, about 165 MB).", ["Aucune voix ne lit encore le texte sur cet ordinateur : mosaik-mcp voice install (français et anglais, environ 165 Mo).", "Noch keine Stimme liest auf diesem Computer Text vor: mosaik-mcp voice install (Französisch und Englisch, etwa 165 MB).", "Ninguna voz lee aún el texto en este ordenador: mosaik-mcp voice install (francés e inglés, unos 165 MB).", "Nessuna voce legge ancora il testo su questo computer: mosaik-mcp voice install (francese e inglese, circa 165 MB).", "Nenhuma voz lê texto neste computador ainda: mosaik-mcp voice install (francês e inglês, cerca de 165 MB)."]),
    ("No voice for {} here: {}.", ["Pas de voix pour {} ici : {}.", "Keine Stimme für {} hier: {}.", "No hay voz para {} aquí: {}.", "Nessuna voce per {} qui: {}.", "Nenhuma voz para {} aqui: {}."]),
    ("Downloading piper and its voices ({}) into {}…", ["Téléchargement de piper et de ses voix ({}) dans {}…", "piper und seine Stimmen ({}) werden nach {} heruntergeladen…", "Descargando piper y sus voces ({}) en {}…", "Download di piper e delle sue voci ({}) in {}…", "Baixando o piper e suas vozes ({}) em {}…"]),
    ("Installed and checked (SHA-256): calls and voice notes can now read text aloud here.", ["Installé et vérifié (SHA-256) : les appels et les messages vocaux peuvent maintenant lire du texte à voix haute ici.", "Installiert und geprüft (SHA-256): Anrufe und Sprachnachrichten können hier jetzt Text vorlesen.", "Instalado y verificado (SHA-256): las llamadas y las notas de voz ya pueden leer texto en voz alta aquí.", "Installato e verificato (SHA-256): chiamate e messaggi vocali ora possono leggere il testo ad alta voce qui.", "Instalado e verificado (SHA-256): chamadas e mensagens de voz já podem ler texto em voz alta aqui."]),
    ("system: no voice on this computer yet: mosaik-mcp voice install (French and English, about 165 MB)", ["système : pas encore de voix sur cet ordinateur : mosaik-mcp voice install (français et anglais, environ 165 Mo)", "System: noch keine Stimme auf diesem Computer: mosaik-mcp voice install (Französisch und Englisch, etwa 165 MB)", "sistema: aún no hay voz en este ordenador: mosaik-mcp voice install (francés e inglés, unos 165 MB)", "sistema: ancora nessuna voce su questo computer: mosaik-mcp voice install (francese e inglese, circa 165 MB)", "sistema: ainda sem voz neste computador: mosaik-mcp voice install (francês e inglês, cerca de 165 MB)"]),
    ("  limits not saved: {}", ["  limites non enregistrées : {}", "  Limits nicht gespeichert: {}", "  límites no guardados: {}", "  limiti non salvati: {}", "  limites não salvos: {}"]),
    ("No voice reads text aloud on this computer. Download one now (French and English, about 165 MB)?", ["Aucune voix ne lit le texte à voix haute sur cet ordinateur. En télécharger une maintenant (français et anglais, environ 165 Mo) ?", "Keine Stimme liest auf diesem Computer Text vor. Jetzt eine herunterladen (Französisch und Englisch, etwa 165 MB)?", "Ninguna voz lee texto en voz alta en este ordenador. ¿Descargar una ahora (francés e inglés, unos 165 MB)?", "Nessuna voce legge il testo ad alta voce su questo computer. Scaricarne una ora (francese e inglese, circa 165 MB)?", "Nenhuma voz lê texto em voz alta neste computador. Baixar uma agora (francês e inglês, cerca de 165 MB)?"]),
    ("  not installed: {} (mosaik-mcp voice install)", ["  non installée : {} (mosaik-mcp voice install)", "  nicht installiert: {} (mosaik-mcp voice install)", "  no instalada: {} (mosaik-mcp voice install)", "  non installata: {} (mosaik-mcp voice install)", "  não instalada: {} (mosaik-mcp voice install)"]),
    ("Not quite ready: the steps above that didn't work are still to do. mosaik-mcp doctor shows what's left.", ["Pas tout à fait prêt : les étapes ci-dessus qui n'ont pas abouti restent à faire. mosaik-mcp doctor montre ce qui reste.", "Noch nicht ganz fertig: Die Schritte oben, die nicht geklappt haben, sind noch zu erledigen. mosaik-mcp doctor zeigt, was fehlt.", "Aún no del todo listo: quedan por hacer los pasos de arriba que no funcionaron. mosaik-mcp doctor muestra lo que falta.", "Non ancora del tutto pronto: restano da fare i passaggi qui sopra che non sono riusciti. mosaik-mcp doctor mostra cosa manca.", "Ainda não está pronto: os passos acima que não funcionaram ainda precisam ser feitos. mosaik-mcp doctor mostra o que falta."]),
    ("Unknown network {}: {}.", ["Réseau inconnu {} : {}.", "Unbekanntes Netzwerk {}: {}.", "Red desconocida {}: {}.", "Rete sconosciuta {}: {}.", "Rede desconhecida {}: {}."]),
    ("Not valid limits JSON: {}", ["JSON de limites invalide : {}", "Kein gültiges Limits-JSON: {}", "JSON de límites no válido: {}", "JSON dei limiti non valido: {}", "JSON de limites inválido: {}"]),
    ("Tokens limited to some tools, networks or chats need MCP Pro (7 days free): mosaik-mcp upgrade", ["Les jetons limités à certains outils, réseaux ou discussions demandent MCP Pro (7 jours gratuits) : mosaik-mcp upgrade", "Tokens, die auf bestimmte Werkzeuge, Netzwerke oder Chats beschränkt sind, brauchen MCP Pro (7 Tage gratis): mosaik-mcp upgrade", "Los tokens limitados a ciertas herramientas, redes o chats requieren MCP Pro (7 días gratis): mosaik-mcp upgrade", "I token limitati ad alcuni strumenti, reti o chat richiedono MCP Pro (7 giorni gratis): mosaik-mcp upgrade", "Tokens limitados a certas ferramentas, redes ou conversas exigem MCP Pro (7 dias grátis): mosaik-mcp upgrade"]),
    ("Token (shown only once): {}", ["Jeton (affiché une seule fois) : {}", "Token (wird nur einmal angezeigt): {}", "Token (solo se muestra una vez): {}", "Token (mostrato una sola volta): {}", "Token (mostrado só uma vez): {}"]),
    ("Revoked.", ["Révoqué.", "Widerrufen.", "Revocado.", "Revocato.", "Revogado."]),
    ("Reading the audit log (who did what over HTTP) needs MCP Pro (7 days free): mosaik-mcp upgrade. It keeps recording in the meantime.", ["Lire le journal d'audit (qui a fait quoi en HTTP) demande MCP Pro (7 jours gratuits) : mosaik-mcp upgrade. Il continue d'enregistrer en attendant.", "Das Audit-Log (wer was über HTTP getan hat) zu lesen braucht MCP Pro (7 Tage gratis): mosaik-mcp upgrade. Es zeichnet bis dahin weiter auf.", "Leer el registro de auditoría (quién hizo qué por HTTP) requiere MCP Pro (7 días gratis): mosaik-mcp upgrade. Mientras tanto sigue registrando.", "Leggere il registro di audit (chi ha fatto cosa via HTTP) richiede MCP Pro (7 giorni gratis): mosaik-mcp upgrade. Nel frattempo continua a registrare.", "Ler o registro de auditoria (quem fez o quê via HTTP) exige MCP Pro (7 dias grátis): mosaik-mcp upgrade. Enquanto isso, ele continua registrando."]),

    // main.rs: http
    ("http takes an address like 127.0.0.1:8765 (or 0.0.0.0:8765 with --insecure-public, behind your own HTTPS proxy).", ["http prend une adresse comme 127.0.0.1:8765 (ou 0.0.0.0:8765 avec --insecure-public, derrière votre propre proxy HTTPS).", "http erwartet eine Adresse wie 127.0.0.1:8765 (oder 0.0.0.0:8765 mit --insecure-public, hinter deinem eigenen HTTPS-Proxy).", "http necesita una dirección como 127.0.0.1:8765 (o 0.0.0.0:8765 con --insecure-public, detrás de tu propio proxy HTTPS).", "http richiede un indirizzo come 127.0.0.1:8765 (o 0.0.0.0:8765 con --insecure-public, dietro il tuo proxy HTTPS).", "http precisa de um endereço como 127.0.0.1:8765 (ou 0.0.0.0:8765 com --insecure-public, atrás do seu próprio proxy HTTPS)."]),
    ("<this server's address>", ["<l'adresse de ce serveur>", "<Adresse dieses Servers>", "<dirección de este servidor>", "<indirizzo di questo server>", "<endereço deste servidor>"]),
    ("mosaik-mcp: the MCP is at {}", ["mosaik-mcp : le MCP est sur {}", "mosaik-mcp: der MCP ist unter {}", "mosaik-mcp: el MCP está en {}", "mosaik-mcp: il MCP è su {}", "mosaik-mcp: o MCP está em {}"]),
    ("  access token: {}", ["  jeton d'accès : {}", "  Zugriffstoken: {}", "  token de acceso: {}", "  token di accesso: {}", "  token de acesso: {}"]),
    ("  read-only token (search and read, nothing sent): {}", ["  jeton en lecture seule (chercher et lire, rien n'est envoyé) : {}", "  Nur-Lese-Token (suchen und lesen, nichts wird gesendet): {}", "  token de solo lectura (buscar y leer, no se envía nada): {}", "  token di sola lettura (cerca e leggi, nulla viene inviato): {}", "  token somente leitura (buscar e ler, nada é enviado): {}"]),
    ("  REST API: /v1/accounts, /v1/chats, /v1/events, /v1/webhooks… (GET /v1/openapi.json), and POST /v1/tools/<tool> (same tokens)", ["  API REST : /v1/accounts, /v1/chats, /v1/events, /v1/webhooks… (GET /v1/openapi.json), et POST /v1/tools/<tool> (mêmes jetons)", "  REST-API: /v1/accounts, /v1/chats, /v1/events, /v1/webhooks… (GET /v1/openapi.json) und POST /v1/tools/<tool> (dieselben Tokens)", "  API REST: /v1/accounts, /v1/chats, /v1/events, /v1/webhooks… (GET /v1/openapi.json) y POST /v1/tools/<tool> (los mismos tokens)", "  API REST: /v1/accounts, /v1/chats, /v1/events, /v1/webhooks… (GET /v1/openapi.json) e POST /v1/tools/<tool> (stessi token)", "  API REST: /v1/accounts, /v1/chats, /v1/events, /v1/webhooks… (GET /v1/openapi.json) e POST /v1/tools/<tool> (os mesmos tokens)"]),
    ("  Plans: /mcp needs MCP Pro; the REST API and webhook flows need MCP Agent; 10 trial runs in all on Free.", ["  Offres : /mcp demande MCP Pro ; l'API REST et les flux webhook demandent MCP Agent ; 10 déclenchements d'essai en tout avec Free.", "  Tarife: /mcp braucht MCP Pro; die REST-API und Webhook-Abläufe brauchen MCP Agent; mit Free insgesamt 10 Testläufe.", "  Planes: /mcp requiere MCP Pro; la API REST y los flujos de webhook requieren MCP Agent; 10 ejecuciones de prueba en total con Free.", "  Piani: /mcp richiede MCP Pro; l'API REST e i flussi webhook richiedono MCP Agent; 10 esecuzioni di prova in tutto con Free.", "  Planos: /mcp exige MCP Pro; a API REST e os fluxos de webhook exigem MCP Agent; 10 execuções de teste no total com o Free."]),
    ("  Reachable from the network without TLS (--insecure-public): only behind your own HTTPS proxy or on a private network.", ["  Accessible depuis le réseau sans TLS (--insecure-public) : seulement derrière votre propre proxy HTTPS ou sur un réseau privé.", "  Aus dem Netzwerk ohne TLS erreichbar (--insecure-public): nur hinter deinem eigenen HTTPS-Proxy oder in einem privaten Netzwerk.", "  Accesible desde la red sin TLS (--insecure-public): solo detrás de tu propio proxy HTTPS o en una red privada.", "  Raggiungibile dalla rete senza TLS (--insecure-public): solo dietro il tuo proxy HTTPS o su una rete privata.", "  Acessível pela rede sem TLS (--insecure-public): só atrás do seu próprio proxy HTTPS ou em uma rede privada."]),
    ("mosaik-mcp: listening on {} without TLS: put it behind HTTPS (Caddy, nginx) before reaching it over the internet, since the token travels with every request.", ["mosaik-mcp : en écoute sur {} sans TLS : mettez-le derrière HTTPS (Caddy, nginx) avant d'y accéder par internet, car le jeton voyage avec chaque requête.", "mosaik-mcp: lauscht auf {} ohne TLS: setze es hinter HTTPS (Caddy, nginx), bevor du es über das Internet erreichst, denn das Token wird mit jeder Anfrage übertragen.", "mosaik-mcp: escuchando en {} sin TLS: ponlo detrás de HTTPS (Caddy, nginx) antes de acceder por internet, ya que el token viaja con cada petición.", "mosaik-mcp: in ascolto su {} senza TLS: mettilo dietro HTTPS (Caddy, nginx) prima di raggiungerlo via internet, perché il token viaggia con ogni richiesta.", "mosaik-mcp: escutando em {} sem TLS: coloque-o atrás de HTTPS (Caddy, nginx) antes de acessá-lo pela internet, pois o token viaja em cada requisição."]),

    // main.rs: login
    ("Connected to {}. Your chats will appear as they sync.", ["Connecté à {}. Vos discussions apparaîtront au fil de la synchronisation.", "Mit {} verbunden. Deine Chats erscheinen, sobald sie synchronisiert sind.", "Conectado a {}. Tus chats aparecerán a medida que se sincronicen.", "Collegato a {}. Le tue chat compariranno man mano che si sincronizzano.", "Conectado ao {}. Suas conversas vão aparecer conforme sincronizam."]),
    ("  Use it from your AI: claude mcp add mosaik -- mosaik-mcp", ["  Utilisez-le depuis votre IA : claude mcp add mosaik -- mosaik-mcp", "  Nutze es aus deiner KI: claude mcp add mosaik -- mosaik-mcp", "  Úsalo desde tu IA: claude mcp add mosaik -- mosaik-mcp", "  Usalo dalla tua IA: claude mcp add mosaik -- mosaik-mcp", "  Use pela sua IA: claude mcp add mosaik -- mosaik-mcp"]),
    ("  Mosaik, the app: https://github.com/kota-zo/Mosaik ⭐", ["  Mosaik, l'appli : https://github.com/kota-zo/Mosaik ⭐", "  Mosaik, die App: https://github.com/kota-zo/Mosaik ⭐", "  Mosaik, la app: https://github.com/kota-zo/Mosaik ⭐", "  Mosaik, l'app: https://github.com/kota-zo/Mosaik ⭐", "  Mosaik, o app: https://github.com/kota-zo/Mosaik ⭐"]),
    ("A browser window is opening: sign in there as usual. It closes by itself once you're in (you have 10 minutes).", ["Une fenêtre de navigateur s'ouvre : connectez-vous-y comme d'habitude. Elle se ferme d'elle-même une fois connecté (vous avez 10 minutes).", "Ein Browserfenster öffnet sich: Melde dich dort wie gewohnt an. Es schließt sich von selbst, sobald du drin bist (du hast 10 Minuten).", "Se abre una ventana del navegador: inicia sesión allí como siempre. Se cierra sola cuando hayas entrado (tienes 10 minutos).", "Si apre una finestra del browser: accedi lì come al solito. Si chiude da sola quando hai effettuato l'accesso (hai 10 minuti).", "Uma janela do navegador está abrindo: entre nela como de costume. Ela fecha sozinha quando você tiver entrado (você tem 10 minutos)."]),
    ("No browser window can be opened here (no Chrome, Chromium, Edge or Brave, no display, or MOSAIK_MCP_NO_BROWSER is set; MOSAIK_MCP_BROWSER=<path> picks one).", ["Aucune fenêtre de navigateur ne peut s'ouvrir ici (pas de Chrome, Chromium, Edge ni Brave, pas d'écran, ou MOSAIK_MCP_NO_BROWSER est défini ; MOSAIK_MCP_BROWSER=<chemin> en désigne un).", "Hier kann kein Browserfenster geöffnet werden (kein Chrome, Chromium, Edge oder Brave, kein Bildschirm, oder MOSAIK_MCP_NO_BROWSER ist gesetzt; MOSAIK_MCP_BROWSER=<Pfad> wählt einen).", "Aquí no se puede abrir una ventana del navegador (no hay Chrome, Chromium, Edge ni Brave, no hay pantalla, o MOSAIK_MCP_NO_BROWSER está definido; MOSAIK_MCP_BROWSER=<ruta> elige uno).", "Qui non si può aprire una finestra del browser (niente Chrome, Chromium, Edge o Brave, nessuno schermo, oppure MOSAIK_MCP_NO_BROWSER è impostato; MOSAIK_MCP_BROWSER=<percorso> ne sceglie uno).", "Nenhuma janela de navegador pode ser aberta aqui (sem Chrome, Chromium, Edge ou Brave, sem tela, ou MOSAIK_MCP_NO_BROWSER está definido; MOSAIK_MCP_BROWSER=<caminho> escolhe um)."]),
    ("Paste the cookies by hand instead (from a browser signed in to that site: F12 → Application → Cookies):", ["Collez plutôt les cookies à la main (depuis un navigateur connecté à ce site : F12 → Application → Cookies) :", "Füge stattdessen die Cookies von Hand ein (aus einem Browser, der bei dieser Seite angemeldet ist: F12 → Application → Cookies):", "Pega las cookies a mano (desde un navegador con la sesión iniciada en ese sitio: F12 → Application → Cookies):", "Incolla invece i cookie a mano (da un browser con l'accesso a quel sito: F12 → Application → Cookies):", "Cole os cookies manualmente (de um navegador conectado a esse site: F12 → Application → Cookies):"]),
    ("Waiting…", ["En attente…", "Warte…", "Esperando…", "In attesa…", "Aguardando…"]),
    ("Unexpected login step: {}", ["Étape de connexion inattendue : {}", "Unerwarteter Anmeldeschritt: {}", "Paso de inicio de sesión inesperado: {}", "Passaggio di accesso imprevisto: {}", "Etapa de login inesperada: {}"]),

    // main.rs: skill
    ("Skill installed in {}", ["Skill installée dans {}", "Skill installiert in {}", "Skill instalada en {}", "Skill installata in {}", "Skill instalada em {}"]),
    ("No such file (SKILL, scripting or workflows).", ["Fichier introuvable (SKILL, scripting ou workflows).", "Keine solche Datei (SKILL, scripting oder workflows).", "No existe ese archivo (SKILL, scripting o workflows).", "File inesistente (SKILL, scripting o workflows).", "Arquivo não encontrado (SKILL, scripting ou workflows)."]),

    // setup.rs
    ("Mosaik MCP setup — your messaging apps for your AI agent, on this computer.", ["Installation de Mosaik MCP — vos messageries pour votre agent IA, sur cet ordinateur.", "Einrichtung von Mosaik MCP — deine Messenger für deinen KI-Agenten, auf diesem Computer.", "Configuración de Mosaik MCP — tus apps de mensajería para tu agente de IA, en este ordenador.", "Configurazione di Mosaik MCP — le tue app di messaggistica per il tuo agente IA, su questo computer.", "Configuração do Mosaik MCP — seus apps de mensagem para o seu agente de IA, neste computador."]),
    ("How do you want to set it up?", ["Comment voulez-vous l'installer ?", "Wie möchtest du es einrichten?", "¿Cómo quieres configurarlo?", "Come vuoi configurarlo?", "Como você quer configurar?"]),
    ("good defaults, 1 minute", ["bons réglages par défaut, 1 minute", "gute Standardwerte, 1 Minute", "buenos valores por defecto, 1 minuto", "buone impostazioni predefinite, 1 minuto", "bons padrões, 1 minuto"]),
    ("choose everything", ["tout choisir", "alles selbst wählen", "elegirlo todo", "scegliere tutto", "escolher tudo"]),
    ("What can the AI do?", ["Que peut faire l'IA ?", "Was darf die KI tun?", "¿Qué puede hacer la IA?", "Cosa può fare l'IA?", "O que a IA pode fazer?"]),
    ("also start chats and manage them (forward, edit, delete, block)", ["aussi ouvrir des conversations et les gérer (transférer, modifier, supprimer, bloquer)", "auch Chats beginnen und verwalten (weiterleiten, bearbeiten, löschen, blockieren)", "también iniciar chats y gestionarlos (reenviar, editar, borrar, bloquear)", "anche avviare chat e gestirle (inoltrare, modificare, eliminare, bloccare)", "também iniciar conversas e gerenciá-las (encaminhar, editar, apagar, bloquear)"]),
    ("Read, reply and manage chats (start, forward, edit, delete, block)", ["Lire, répondre et gérer les conversations (ouvrir, transférer, modifier, supprimer, bloquer)", "Lesen, antworten und Chats verwalten (beginnen, weiterleiten, bearbeiten, löschen, blockieren)", "Leer, responder y gestionar chats (iniciar, reenviar, editar, borrar, bloquear)", "Leggere, rispondere e gestire le chat (avviare, inoltrare, modificare, eliminare, bloccare)", "Ler, responder e gerenciar conversas (iniciar, encaminhar, editar, apagar, bloquear)"]),
    ("every network", ["tous les réseaux", "alle Netzwerke", "todas las redes", "tutte le reti", "todas as redes"]),
    ("  {}: its entry has settings of its own: left as it is", ["  {} : son entrée a ses propres réglages : laissée telle quelle", "  {}: Der Eintrag hat eigene Einstellungen: unverändert gelassen", "  {}: su entrada tiene ajustes propios: se deja como está", "  {}: la sua voce ha impostazioni proprie: lasciata com'è", "  {}: a entrada tem configurações próprias: deixada como está"]),
    ("  {}: keeps its tools ({})", ["  {} : garde ses outils ({})", "  {}: behält seine Werkzeuge ({})", "  {}: conserva sus herramientas ({})", "  {}: mantiene i suoi strumenti ({})", "  {}: mantém suas ferramentas ({})"]),
    ("This couldn't be saved on this computer, so it isn't done for good: try again. To close the remote address at once: mosaik-mcp remote off", ["Impossible de l'enregistrer sur cet ordinateur, ce n'est donc pas définitif : réessayez. Pour fermer tout de suite l'adresse distante : mosaik-mcp remote off", "Das konnte auf diesem Computer nicht gespeichert werden und gilt daher nicht dauerhaft: Versuch es noch einmal. Um die Remote-Adresse sofort zu schließen: mosaik-mcp remote off", "No se pudo guardar en este ordenador, así que no es definitivo: inténtalo de nuevo. Para cerrar ya la dirección remota: mosaik-mcp remote off", "Non è stato possibile salvarlo su questo computer, quindi non è definitivo: riprova. Per chiudere subito l'indirizzo remoto: mosaik-mcp remote off", "Não foi possível salvar neste computador, então não é definitivo: tente de novo. Para fechar já o endereço remoto: mosaik-mcp remote off"]),
    ("This is the MCP server: an AI app starts it and talks to it. To set it up: mosaik-mcp setup · to check it: mosaik-mcp doctor · everything else: mosaik-mcp help", ["Ceci est le serveur MCP : une appli d'IA le lance et lui parle. Pour l'installer : mosaik-mcp setup · pour le vérifier : mosaik-mcp doctor · tout le reste : mosaik-mcp help", "Das ist der MCP-Server: Eine KI-App startet ihn und spricht mit ihm. Einrichten: mosaik-mcp setup · prüfen: mosaik-mcp doctor · alles andere: mosaik-mcp help", "Este es el servidor MCP: una app de IA lo inicia y habla con él. Para configurarlo: mosaik-mcp setup · para comprobarlo: mosaik-mcp doctor · todo lo demás: mosaik-mcp help", "Questo è il server MCP: un'app di IA lo avvia e gli parla. Per configurarlo: mosaik-mcp setup · per controllarlo: mosaik-mcp doctor · tutto il resto: mosaik-mcp help", "Este é o servidor MCP: um app de IA o inicia e fala com ele. Para configurar: mosaik-mcp setup · para verificar: mosaik-mcp doctor · todo o resto: mosaik-mcp help"]),
    ("transcription on this computer needs Linux or Windows with an AVX2 processor (not macOS yet): use a provider instead (mosaik-mcp voice set stt gemini)", ["la transcription sur cet ordinateur demande Linux ou Windows avec un processeur AVX2 (pas encore macOS) : utilisez un fournisseur (mosaik-mcp voice set stt gemini)", "Transkription auf diesem Computer braucht Linux oder Windows mit AVX2-Prozessor (noch nicht macOS): Nimm einen Anbieter (mosaik-mcp voice set stt gemini)", "la transcripción en este ordenador necesita Linux o Windows con un procesador AVX2 (macOS aún no): usa un proveedor (mosaik-mcp voice set stt gemini)", "la trascrizione su questo computer richiede Linux o Windows con un processore AVX2 (non ancora macOS): usa un fornitore (mosaik-mcp voice set stt gemini)", "a transcrição neste computador precisa de Linux ou Windows com processador AVX2 (macOS ainda não): use um provedor (mosaik-mcp voice set stt gemini)"]),
    ("local, once its model is installed", ["local, une fois son modèle installé", "lokal, sobald das Modell installiert ist", "local, cuando su modelo esté instalado", "locale, una volta installato il modello", "local, quando o modelo estiver instalado"]),
    ("Help: {} (this report names no account and no folder of yours)", ["Aide : {} (ce rapport ne nomme aucun de vos comptes ni dossiers)", "Hilfe: {} (dieser Bericht nennt keines deiner Konten und keinen deiner Ordner)", "Ayuda: {} (este informe no nombra ninguna cuenta ni carpeta tuya)", "Aiuto: {} (questo rapporto non nomina alcun tuo account né cartella)", "Ajuda: {} (este relatório não cita nenhuma conta nem pasta sua)"]),
    ("read and search only", ["lire et chercher seulement", "nur lesen und suchen", "solo leer y buscar", "solo leggere e cercare", "só ler e buscar"]),
    ("also reply, react, send files and voice notes", ["aussi répondre, réagir, envoyer des fichiers et des messages vocaux", "auch antworten, reagieren, Dateien und Sprachnachrichten senden", "también responder, reaccionar, enviar archivos y notas de voz", "anche rispondere, reagire, inviare file e messaggi vocali", "também responder, reagir, enviar arquivos e mensagens de voz"]),
    ("also place and answer calls", ["aussi passer et prendre des appels", "auch Anrufe tätigen und annehmen", "también hacer y contestar llamadas", "anche fare e ricevere chiamate", "também fazer e atender chamadas"]),
    ("everything (automations, broadcasts, scripts: MCP Agent)", ["tout (automatisations, diffusions, scripts : MCP Agent)", "alles (Automationen, Broadcasts, Skripte: MCP Agent)", "todo (automatizaciones, difusiones, scripts: MCP Agent)", "tutto (automazioni, broadcast, script: MCP Agent)", "tudo (automações, transmissões, scripts: MCP Agent)"]),
    ("Should it ask you before the AI calls someone, sends a broadcast or deletes something?", ["Vous demander avant que l'IA appelle quelqu'un, envoie une diffusion ou supprime quelque chose ?", "Dich fragen, bevor die KI jemanden anruft, einen Broadcast sendet oder etwas löscht?", "¿Preguntarte antes de que la IA llame a alguien, envíe una difusión o borre algo?", "Chiederti prima che l'IA chiami qualcuno, invii un broadcast o cancelli qualcosa?", "Perguntar a você antes de a IA ligar para alguém, enviar uma transmissão ou apagar algo?"]),
    ("yes, when your AI app can ask", ["oui, quand votre appli d'IA sait demander", "ja, wenn deine KI-App fragen kann", "sí, cuando tu app de IA pueda preguntar", "sì, quando la tua app di IA può chiedere", "sim, quando seu app de IA puder perguntar"]),
    ("always: refuse when it can't ask", ["toujours : refuser quand elle ne sait pas demander", "immer: ablehnen, wenn sie nicht fragen kann", "siempre: rechazar cuando no pueda preguntar", "sempre: rifiutare quando non può chiedere", "sempre: recusar quando ele não puder perguntar"]),
    ("never ask", ["ne jamais demander", "nie fragen", "no preguntar nunca", "non chiedere mai", "nunca perguntar"]),
    ("Keep the send limits (a human pace on each network, to avoid bans)?", ["Garder les limites d'envoi (un rythme humain sur chaque réseau, pour éviter les bannissements) ?", "Die Sendelimits behalten (ein menschliches Tempo in jedem Netzwerk, gegen Sperren)?", "¿Mantener los límites de envío (un ritmo humano en cada red, para evitar bloqueos)?", "Mantenere i limiti di invio (un ritmo umano su ogni rete, per evitare i ban)?", "Manter os limites de envio (um ritmo humano em cada rede, para evitar bloqueios)?"]),
    ("Voices for calls and voice notes", ["Voix pour les appels et les messages vocaux", "Stimmen für Anrufe und Sprachnachrichten", "Voces para llamadas y notas de voz", "Voci per chiamate e messaggi vocali", "Vozes para chamadas e mensagens de voz"]),
    ("on this computer (free; a 60 MB model downloads when first needed)", ["sur cet ordinateur (gratuit ; un modèle de 60 Mo se télécharge la première fois)", "auf diesem Computer (gratis; ein 60-MB-Modell wird beim ersten Bedarf heruntergeladen)", "en este ordenador (gratis; un modelo de 60 MB se descarga la primera vez)", "su questo computer (gratis; un modello da 60 MB si scarica al primo utilizzo)", "neste computador (grátis; um modelo de 60 MB é baixado na primeira vez)"]),
    ("OpenAI or a compatible API (your key)", ["OpenAI ou une API compatible (votre clé)", "OpenAI oder eine kompatible API (dein Schlüssel)", "OpenAI o una API compatible (tu clave)", "OpenAI o un'API compatibile (la tua chiave)", "OpenAI ou uma API compatível (sua chave)"]),
    ("Gemini: listening, voice and answers with one Google AI Studio key (free tier)", ["Gemini : écoute, voix et réponses avec une seule clé Google AI Studio (offre gratuite)", "Gemini: Zuhören, Stimme und Antworten mit einem Google-AI-Studio-Schlüssel (kostenlose Stufe)", "Gemini: escucha, voz y respuestas con una sola clave de Google AI Studio (nivel gratuito)", "Gemini: ascolto, voce e risposte con una sola chiave Google AI Studio (livello gratuito)", "Gemini: escuta, voz e respostas com uma só chave do Google AI Studio (nível gratuito)"]),
    ("Gemini API key, from aistudio.google.com/apikey (leave empty to use GEMINI_API_KEY or GOOGLE_API_KEY):", ["Clé d'API Gemini, sur aistudio.google.com/apikey (laisser vide pour utiliser GEMINI_API_KEY ou GOOGLE_API_KEY) :", "Gemini-API-Schlüssel, von aistudio.google.com/apikey (leer lassen, um GEMINI_API_KEY oder GOOGLE_API_KEY zu nutzen):", "Clave de API de Gemini, de aistudio.google.com/apikey (déjala vacía para usar GEMINI_API_KEY o GOOGLE_API_KEY):", "Chiave API di Gemini, da aistudio.google.com/apikey (lascia vuoto per usare GEMINI_API_KEY o GOOGLE_API_KEY):", "Chave de API do Gemini, em aistudio.google.com/apikey (deixe vazio para usar GEMINI_API_KEY ou GOOGLE_API_KEY):"]),
    ("ElevenLabs natural voice, with listening on this computer (your key)", ["voix naturelle ElevenLabs, écoute sur cet ordinateur (votre clé)", "natürliche Stimme von ElevenLabs, Zuhören auf diesem Computer (dein Schlüssel)", "voz natural de ElevenLabs, escucha en este ordenador (tu clave)", "voce naturale ElevenLabs, ascolto su questo computer (la tua chiave)", "voz natural da ElevenLabs, escuta neste computador (sua chave)"]),
    ("decide later", ["décider plus tard", "später entscheiden", "decidir más tarde", "decidere più tardi", "decidir depois"]),
    ("OpenAI API key (stored in the data folder, readable only by you; leave empty to use OPENAI_API_KEY):", ["Clé d'API OpenAI (gardée dans le dossier de données, lisible par vous seul ; laissez vide pour utiliser OPENAI_API_KEY) :", "OpenAI-API-Schlüssel (im Datenordner gespeichert, nur für dich lesbar; leer lassen, um OPENAI_API_KEY zu verwenden):", "Clave de API de OpenAI (se guarda en la carpeta de datos, solo tú puedes leerla; déjala vacía para usar OPENAI_API_KEY):", "Chiave API di OpenAI (salvata nella cartella dati, leggibile solo da te; lascia vuoto per usare OPENAI_API_KEY):", "Chave de API da OpenAI (guardada na pasta de dados, só você pode ler; deixe vazio para usar OPENAI_API_KEY):"]),
    ("API URL:", ["URL de l'API :", "API-URL:", "URL de la API:", "URL dell'API:", "URL da API:"]),
    ("ElevenLabs API key (leave empty to use ELEVENLABS_API_KEY):", ["Clé d'API ElevenLabs (laissez vide pour utiliser ELEVENLABS_API_KEY) :", "ElevenLabs-API-Schlüssel (leer lassen, um ELEVENLABS_API_KEY zu verwenden):", "Clave de API de ElevenLabs (déjala vacía para usar ELEVENLABS_API_KEY):", "Chiave API di ElevenLabs (lascia vuoto per usare ELEVENLABS_API_KEY):", "Chave de API da ElevenLabs (deixe vazio para usar ELEVENLABS_API_KEY):"]),
    ("Download the speech-to-text model now (transcription on this computer, included in every plan)?", ["Télécharger le modèle de transcription maintenant (transcription sur cet ordinateur, incluse dans toutes les offres) ?", "Das Spracherkennungsmodell jetzt herunterladen (Transkription auf diesem Computer, in jedem Tarif enthalten)?", "¿Descargar ahora el modelo de voz a texto (transcripción en este ordenador, incluida en todos los planes)?", "Scaricare ora il modello da voce a testo (trascrizione su questo computer, inclusa in tutti i piani)?", "Baixar agora o modelo de voz para texto (transcrição neste computador, incluída em todos os planos)?"]),
    ("base, 60 MB (good for most)", ["base, 60 Mo (convient à la plupart)", "base, 60 MB (gut für die meisten)", "base, 60 MB (bueno para casi todos)", "base, 60 MB (va bene per quasi tutti)", "base, 60 MB (bom para a maioria)"]),
    ("tiny, 32 MB (fastest)", ["tiny, 32 Mo (le plus rapide)", "tiny, 32 MB (am schnellsten)", "tiny, 32 MB (el más rápido)", "tiny, 32 MB (il più veloce)", "tiny, 32 MB (o mais rápido)"]),
    ("small, 190 MB (best)", ["small, 190 Mo (le meilleur)", "small, 190 MB (am besten)", "small, 190 MB (el mejor)", "small, 190 MB (il migliore)", "small, 190 MB (o melhor)"]),
    ("later: mosaik-mcp whisper install", ["plus tard : mosaik-mcp whisper install", "später: mosaik-mcp whisper install", "más tarde: mosaik-mcp whisper install", "più tardi: mosaik-mcp whisper install", "depois: mosaik-mcp whisper install"]),
    ("  downloading {}…", ["  téléchargement de {}…", "  lade {} herunter…", "  descargando {}…", "  download di {}…", "  baixando {}…"]),
    ("  installed and checked (SHA-256)", ["  installé et vérifié (SHA-256)", "  installiert und geprüft (SHA-256)", "  instalado y verificado (SHA-256)", "  installato e verificato (SHA-256)", "  instalado e verificado (SHA-256)"]),
    ("  not installed: {} (mosaik-mcp whisper install {})", ["  non installé : {} (mosaik-mcp whisper install {})", "  nicht installiert: {} (mosaik-mcp whisper install {})", "  no instalado: {} (mosaik-mcp whisper install {})", "  non installato: {} (mosaik-mcp whisper install {})", "  não instalado: {} (mosaik-mcp whisper install {})"]),
    ("  voices not saved: {}", ["  voix non enregistrées : {}", "  Stimmen nicht gespeichert: {}", "  voces no guardadas: {}", "  voci non salvate: {}", "  vozes não salvas: {}"]),
    ("Add it to {}?", ["L'ajouter à {} ?", "Zu {} hinzufügen?", "¿Añadirlo a {}?", "Aggiungerlo a {}?", "Adicionar ao {}?"]),
    ("  Claude Code: not added (it may already have a \"mosaik\" server: run claude mcp remove mosaik, then setup again)", ["  Claude Code : non ajouté (il a peut-être déjà un serveur \"mosaik\" : lancez claude mcp remove mosaik, puis à nouveau setup)", "  Claude Code: nicht hinzugefügt (vielleicht hat es schon einen Server \"mosaik\": führe claude mcp remove mosaik aus, dann erneut setup)", "  Claude Code: no añadido (puede que ya tenga un servidor \"mosaik\": ejecuta claude mcp remove mosaik y luego setup otra vez)", "  Claude Code: non aggiunto (forse ha già un server \"mosaik\": esegui claude mcp remove mosaik, poi di nuovo setup)", "  Claude Code: não adicionado (talvez já tenha um servidor \"mosaik\": rode claude mcp remove mosaik e depois setup de novo)"]),
    ("No AI app found to add it to. Add it by hand:\n  command: {}\n  args: {}", ["Aucune appli d'IA trouvée où l'ajouter. Ajoutez-le à la main :\n  commande : {}\n  arguments : {}", "Keine KI-App gefunden, der es hinzugefügt werden kann. Füge es von Hand hinzu:\n  Befehl: {}\n  Argumente: {}", "No se encontró ninguna app de IA donde añadirlo. Añádelo a mano:\n  comando: {}\n  argumentos: {}", "Nessuna app di IA trovata a cui aggiungerlo. Aggiungilo a mano:\n  comando: {}\n  argomenti: {}", "Nenhum app de IA encontrado para adicionar. Adicione manualmente:\n  comando: {}\n  argumentos: {}"]),
    ("Added to {} (restart them to see Mosaik).", ["Ajouté à {} (redémarrez-les pour voir Mosaik).", "Zu {} hinzugefügt (starte sie neu, um Mosaik zu sehen).", "Añadido a {} (reinícialas para ver Mosaik).", "Aggiunto a {} (riavviale per vedere Mosaik).", "Adicionado a {} (reinicie-os para ver o Mosaik)."]),
    ("Connect a network now? ({}, or Enter to skip)", ["Connecter un réseau maintenant ? ({}, ou Entrée pour passer)", "Jetzt ein Netzwerk verbinden? ({}, oder Enter zum Überspringen)", "¿Conectar una red ahora? ({}, o Intro para omitir)", "Collegare una rete ora? ({}, o Invio per saltare)", "Conectar uma rede agora? ({}, ou Enter para pular)"]),
    ("Ready.", ["C'est prêt.", "Fertig.", "Listo.", "Pronto.", "Pronto."]),
    ("Ask your AI: \"What did I miss on WhatsApp?\" — or \"set up an away message\".", ["Demandez à votre IA : « Qu'est-ce que j'ai manqué sur WhatsApp ? » — ou « configurer un message d'absence ».", "Frag deine KI: „Was habe ich auf WhatsApp verpasst?“ — oder „richte eine Abwesenheitsnachricht ein“.", "Pregunta a tu IA: «¿Qué me he perdido en WhatsApp?» — o «configura un mensaje de ausencia».", "Chiedi alla tua IA: «Cosa mi sono perso su WhatsApp?» — oppure «imposta un messaggio di assenza».", "Pergunte à sua IA: \"O que perdi no WhatsApp?\" — ou \"configure uma mensagem de ausência\"."]),
    ("More networks: mosaik-mcp login · check everything: mosaik-mcp doctor · help: {}", ["Plus de réseaux : mosaik-mcp login · tout vérifier : mosaik-mcp doctor · aide : {}", "Mehr Netzwerke: mosaik-mcp login · alles prüfen: mosaik-mcp doctor · Hilfe: {}", "Más redes: mosaik-mcp login · comprobarlo todo: mosaik-mcp doctor · ayuda: {}", "Altre reti: mosaik-mcp login · controllare tutto: mosaik-mcp doctor · aiuto: {}", "Mais redes: mosaik-mcp login · verificar tudo: mosaik-mcp doctor · ajuda: {}"]),

    // doctor.rs
    ("mosaik-mcp {} — data folder {}", ["mosaik-mcp {} — dossier de données {}", "mosaik-mcp {} — Datenordner {}", "mosaik-mcp {} — carpeta de datos {}", "mosaik-mcp {} — cartella dati {}", "mosaik-mcp {} — pasta de dados {}"]),
    ("Accounts", ["Comptes", "Konten", "Cuentas", "Account", "Contas"]),
    ("no account connected", ["aucun compte connecté", "kein Konto verbunden", "ninguna cuenta conectada", "nessun account collegato", "nenhuma conta conectada"]),
    ("Plan", ["Offre", "Tarif", "Plan", "Piano", "Plano"]),
    ("plan", ["offre", "Tarif", "plan", "piano", "plano"]),
    ("unknown", ["inconnue", "unbekannt", "desconocido", "sconosciuto", "desconhecido"]),
    ("On your phone, connected to the same Wi-Fi as this computer, scan this code (or open the address below):", ["Sur votre téléphone, connecté au même Wi-Fi que cet ordinateur, scannez ce code (ou ouvrez l'adresse ci-dessous) :", "Scannen Sie diesen Code mit Ihrem Handy im selben WLAN wie dieser Computer (oder öffnen Sie die Adresse unten):", "En tu teléfono, conectado a la misma Wi-Fi que este ordenador, escanea este código (o abre la dirección de abajo):", "Sul telefono, connesso alla stessa Wi-Fi di questo computer, scansiona questo codice (o apri l'indirizzo qui sotto):", "No seu telemóvel, ligado à mesma Wi-Fi que este computador, leia este código (ou abra o endereço abaixo):"]),
    ("The page travels on your local network without encryption: on a shared or public Wi-Fi, prefer a QR code or pairing code over a password.", ["La page circule sur votre réseau local sans chiffrement : sur un Wi-Fi partagé ou public, préférez un QR code ou un code d'appairage à un mot de passe.", "Die Seite läuft unverschlüsselt über Ihr lokales Netz: In einem geteilten oder öffentlichen WLAN lieber QR-Code oder Kopplungscode statt Passwort.", "La página viaja por tu red local sin cifrar: en una Wi-Fi compartida o pública, mejor un código QR o de vinculación que una contraseña.", "La pagina viaggia sulla rete locale senza cifratura: su una Wi-Fi condivisa o pubblica, preferisci un codice QR o di abbinamento a una password.", "A página circula na sua rede local sem encriptação: numa Wi-Fi partilhada ou pública, prefira um código QR ou de emparelhamento a uma palavra-passe."]),
    ("It is opening in your browser.", ["Elle s'ouvre dans votre navigateur.", "Sie öffnet sich in Ihrem Browser.", "Se está abriendo en tu navegador.", "Si sta aprendo nel browser.", "Está a abrir no seu navegador."]),
    ("Open it in your browser.", ["Ouvrez-la dans votre navigateur.", "Öffnen Sie sie in Ihrem Browser.", "Ábrela en tu navegador.", "Aprila nel browser.", "Abra-a no seu navegador."]),
    ("The page expired before an account was connected: run the command again.", ["La page a expiré avant qu'un compte soit connecté : relancez la commande.", "Die Seite ist abgelaufen, bevor ein Konto verbunden wurde: Führen Sie den Befehl erneut aus.", "La página caducó antes de conectar una cuenta: vuelve a ejecutar el comando.", "La pagina è scaduta prima che un account fosse collegato: esegui di nuovo il comando.", "A página expirou antes de uma conta ser ligada: execute o comando de novo."]),
    ("Sign-in page: {}", ["Page de connexion : {}", "Anmeldeseite: {}", "Página de inicio de sesión: {}", "Pagina di accesso: {}", "Página de início de sessão: {}"]),
    ("Waiting for you to sign in there ({} minutes; Ctrl-C to stop)…", ["En attente de votre connexion sur la page ({} minutes ; Ctrl-C pour arrêter)…", "Warte auf Ihre Anmeldung dort ({} Minuten; Strg-C zum Abbrechen)…", "Esperando a que inicies sesión allí ({} minutos; Ctrl-C para parar)…", "In attesa del tuo accesso lì ({} minuti; Ctrl-C per fermare)…", "À espera que inicie sessão lá ({} minutos; Ctrl-C para parar)…"]),
    ("Keep mosaik-mcp running in the background, started with your computer? Your accounts stay connected even when no AI app is open (recommended; the remote MCP needs it).", ["Garder mosaik-mcp en arrière-plan, lancé avec votre ordinateur ? Vos comptes restent connectés même quand aucune appli d'IA n'est ouverte (recommandé ; le MCP à distance en a besoin).", "mosaik-mcp im Hintergrund laufen lassen, mit dem Computer gestartet? Ihre Konten bleiben verbunden, auch wenn keine KI-App offen ist (empfohlen; das Remote-MCP braucht es).", "¿Mantener mosaik-mcp en segundo plano, iniciado con tu ordenador? Tus cuentas siguen conectadas aunque no haya ninguna app de IA abierta (recomendado; el MCP remoto lo necesita).", "Tenere mosaik-mcp in background, avviato con il computer? I tuoi account restano collegati anche quando nessuna app di IA è aperta (consigliato; l'MCP remoto ne ha bisogno).", "Manter o mosaik-mcp em segundo plano, iniciado com o computador? As suas contas ficam ligadas mesmo sem nenhuma app de IA aberta (recomendado; o MCP remoto precisa disso)."]),
    ("connect one later (mosaik-mcp login <network>, or ask your AI)", ["plus tard (mosaik-mcp login <réseau>, ou demandez à votre IA)", "später (mosaik-mcp login <Netzwerk> oder Ihre KI fragen)", "más tarde (mosaik-mcp login <red>, o pídeselo a tu IA)", "più tardi (mosaik-mcp login <rete>, o chiedi alla tua IA)", "mais tarde (mosaik-mcp login <rede>, ou peça à sua IA)"]),
    ("Connect an account now? Pick a network:", ["Connecter un compte maintenant ? Choisissez un réseau :", "Jetzt ein Konto verbinden? Wählen Sie ein Netzwerk:", "¿Conectar una cuenta ahora? Elige una red:", "Collegare un account ora? Scegli una rete:", "Ligar uma conta agora? Escolha uma rede:"]),
    ("here, in this terminal", ["ici, dans ce terminal", "hier, in diesem Terminal", "aquí, en este terminal", "qui, in questo terminale", "aqui, neste terminal"]),
    ("on Mosaik's page, in your browser on this computer", ["sur la page Mosaik, dans votre navigateur sur cet ordinateur", "auf der Mosaik-Seite, im Browser dieses Computers", "en la página de Mosaik, en el navegador de este ordenador", "sulla pagina di Mosaik, nel browser di questo computer", "na página do Mosaik, no navegador deste computador"]),
    ("on Mosaik's page, on your phone on the same Wi-Fi (a QR code to scan)", ["sur la page Mosaik, sur votre téléphone dans le même Wi-Fi (un QR code à scanner)", "auf der Mosaik-Seite, auf Ihrem Handy im selben WLAN (QR-Code zum Scannen)", "en la página de Mosaik, en tu teléfono en la misma Wi-Fi (un código QR para escanear)", "sulla pagina di Mosaik, sul telefono nella stessa Wi-Fi (un codice QR da scansionare)", "na página do Mosaik, no telemóvel na mesma Wi-Fi (um código QR para ler)"]),
    ("Connect another account?", ["Connecter un autre compte ?", "Ein weiteres Konto verbinden?", "¿Conectar otra cuenta?", "Collegare un altro account?", "Ligar outra conta?"]),
    ("Summary", ["Bilan", "Zusammenfassung", "Resumen", "Riepilogo", "Resumo"]),
    ("no AI app set up (see above how to add it by hand)", ["aucune appli d'IA configurée (voir plus haut comment l'ajouter à la main)", "keine KI-App eingerichtet (siehe oben, wie man es von Hand hinzufügt)", "ninguna app de IA configurada (mira arriba cómo añadirlo a mano)", "nessuna app di IA configurata (vedi sopra come aggiungerlo a mano)", "nenhuma app de IA configurada (veja acima como adicionar à mão)"]),
    ("runs in the background, with your computer", ["tourne en arrière-plan, avec votre ordinateur", "läuft im Hintergrund, mit Ihrem Computer", "funciona en segundo plano, con tu ordenador", "gira in background, con il tuo computer", "corre em segundo plano, com o seu computador"]),
    ("not in the background: runs while an AI app uses it (mosaik-mcp daemon install to change)", ["pas en arrière-plan : tourne tant qu'une appli d'IA l'utilise (mosaik-mcp daemon install pour changer)", "nicht im Hintergrund: läuft, solange eine KI-App es nutzt (mosaik-mcp daemon install zum Ändern)", "no en segundo plano: funciona mientras una app de IA lo usa (mosaik-mcp daemon install para cambiarlo)", "non in background: gira finché un'app di IA lo usa (mosaik-mcp daemon install per cambiare)", "não em segundo plano: corre enquanto uma app de IA o usa (mosaik-mcp daemon install para mudar)"]),
    ("no account yet: mosaik-mcp login <network> --web, or ask your AI \"connect my WhatsApp\"", ["aucun compte encore : mosaik-mcp login <réseau> --web, ou demandez à votre IA « connecte mon WhatsApp »", "noch kein Konto: mosaik-mcp login <Netzwerk> --web, oder fragen Sie Ihre KI „verbinde mein WhatsApp“", "aún sin cuenta: mosaik-mcp login <red> --web, o pide a tu IA «conecta mi WhatsApp»", "ancora nessun account: mosaik-mcp login <rete> --web, o chiedi alla tua IA «collega il mio WhatsApp»", "ainda sem conta: mosaik-mcp login <rede> --web, ou peça à sua IA «liga o meu WhatsApp»"]),
    ("  Type the number or the name of one of these.", ["  Tapez le numéro ou le nom de l'un d'eux.", "  Geben Sie die Nummer oder den Namen ein.", "  Escribe el número o el nombre de una opción.", "  Digita il numero o il nome di una di queste.", "  Escreva o número ou o nome de uma delas."]),
    ("  Claude Code: not added ({})", ["  Claude Code : non ajouté ({})", "  Claude Code: nicht hinzugefügt ({})", "  Claude Code: no añadido ({})", "  Claude Code: non aggiunto ({})", "  Claude Code: não adicionado ({})"]),
    ("  Codex: not added ({})", ["  Codex : non ajouté ({})", "  Codex: nicht hinzugefügt ({})", "  Codex: no añadido ({})", "  Codex: non aggiunto ({})", "  Codex: não adicionado ({})"]),
    ("  Your chats will appear as they sync.", ["  Vos discussions apparaîtront au fil de la synchronisation.", "  Ihre Chats erscheinen nach und nach beim Synchronisieren.", "  Tus chats aparecerán a medida que se sincronicen.", "  Le tue chat appariranno man mano che si sincronizzano.", "  As suas conversas aparecerão à medida que sincronizam."]),
    ("Connect your accounts on the page (as many as you like). Press Enter here when you're done.", ["Connectez vos comptes sur la page (autant que vous voulez). Appuyez sur Entrée ici quand vous avez fini.", "Verbinden Sie Ihre Konten auf der Seite (so viele Sie möchten). Drücken Sie hier Enter, wenn Sie fertig sind.", "Conecta tus cuentas en la página (las que quieras). Pulsa Intro aquí cuando termines.", "Collega i tuoi account sulla pagina (quanti vuoi). Premi Invio qui quando hai finito.", "Conecte as suas contas na página (quantas quiser). Pressione Enter aqui quando terminar."]),
    ("Connected to {} ({}).", ["Connecté à {} ({}).", "Verbunden mit {} ({}).", "Conectado a {} ({}).", "Collegato a {} ({}).", "Conectado a {} ({})."]),
    ("Connect your accounts. Where?", ["Connecter vos comptes. Où ?", "Konten verbinden. Wo?", "Conectar tus cuentas. ¿Dónde?", "Collega i tuoi account. Dove?", "Conectar as suas contas. Onde?"]),
    ("on Mosaik's page in your browser: every network and the accounts already connected (easiest)", ["sur la page Mosaik dans votre navigateur : tous les réseaux et les comptes déjà connectés (le plus simple)", "auf der Mosaik-Seite in Ihrem Browser: alle Netzwerke und die bereits verbundenen Konten (am einfachsten)", "en la página de Mosaik en tu navegador: todas las redes y las cuentas ya conectadas (lo más fácil)", "sulla pagina di Mosaik nel browser: tutte le reti e gli account già collegati (il più semplice)", "na página do Mosaik no seu navegador: todas as redes e as contas já conectadas (o mais fácil)"]),
    ("on your phone on the same Wi-Fi (a QR code to scan)", ["sur votre téléphone dans le même Wi-Fi (un QR code à scanner)", "auf Ihrem Telefon im selben WLAN (ein QR-Code zum Scannen)", "en tu teléfono en la misma Wi-Fi (un código QR que escanear)", "sul telefono nella stessa Wi-Fi (un codice QR da scansionare)", "no seu telefone na mesma Wi-Fi (um código QR para ler)"]),
    ("later (mosaik-mcp login, or ask your AI \"connect my WhatsApp\")", ["plus tard (mosaik-mcp login, ou demandez à votre IA « connecte mon WhatsApp »)", "später (mosaik-mcp login, oder bitten Sie Ihre KI „verbinde mein WhatsApp“)", "más tarde (mosaik-mcp login, o pide a tu IA «conecta mi WhatsApp»)", "più tardi (mosaik-mcp login, o chiedi alla tua IA «collega il mio WhatsApp»)", "mais tarde (mosaik-mcp login, ou peça à sua IA «conecta o meu WhatsApp»)"]),
    ("done", ["terminé", "fertig", "listo", "fatto", "concluído"]),
    ("Pick a network to connect (✓: accounts already connected):", ["Choisissez un réseau à connecter (✓ : comptes déjà connectés) :", "Wählen Sie ein Netzwerk (✓: bereits verbundene Konten):", "Elige una red para conectar (✓: cuentas ya conectadas):", "Scegli una rete da collegare (✓: account già collegati):", "Escolha uma rede para conectar (✓: contas já conectadas):"]),
    ("no account yet: mosaik-mcp login, or ask your AI \"connect my WhatsApp\"", ["aucun compte pour l'instant : mosaik-mcp login, ou demandez à votre IA « connecte mon WhatsApp »", "noch kein Konto: mosaik-mcp login, oder bitten Sie Ihre KI „verbinde mein WhatsApp“", "aún no hay cuentas: mosaik-mcp login, o pide a tu IA «conecta mi WhatsApp»", "ancora nessun account: mosaik-mcp login, o chiedi alla tua IA «collega il mio WhatsApp»", "ainda sem contas: mosaik-mcp login, ou peça à sua IA «conecta o meu WhatsApp»"]),
    ("the mosaik-mcp command works in the terminal", ["la commande mosaik-mcp marche dans le terminal", "der Befehl mosaik-mcp funktioniert im Terminal", "el comando mosaik-mcp funciona en el terminal", "il comando mosaik-mcp funziona nel terminale", "o comando mosaik-mcp funciona no terminal"]),
    ("the mosaik-mcp command works in a new terminal (in ~/.local/bin)", ["la commande mosaik-mcp marche dans un nouveau terminal (dans ~/.local/bin)", "der Befehl mosaik-mcp funktioniert in einem neuen Terminal (in ~/.local/bin)", "el comando mosaik-mcp funciona en un terminal nuevo (en ~/.local/bin)", "il comando mosaik-mcp funziona in un nuovo terminale (in ~/.local/bin)", "o comando mosaik-mcp funciona num terminal novo (em ~/.local/bin)"]),
    ("no mosaik-mcp command in the terminal: use npx mosaik-mcp", ["pas de commande mosaik-mcp dans le terminal : utilisez npx mosaik-mcp", "kein Befehl mosaik-mcp im Terminal: nutzen Sie npx mosaik-mcp", "no hay comando mosaik-mcp en el terminal: usa npx mosaik-mcp", "nessun comando mosaik-mcp nel terminale: usa npx mosaik-mcp", "sem comando mosaik-mcp no terminal: use npx mosaik-mcp"]),
    ("{} events put aside will be sent again by the running mosaik-mcp (while sending isn't stopped and the plan is MCP Agent); webhook list shows what is left.", ["{} événements mis de côté seront renvoyés par le mosaik-mcp en marche (tant que les envois ne sont pas arrêtés et que l'offre est MCP Agent) ; webhook list montre ce qui reste.", "{} zurückgestellte Ereignisse werden vom laufenden mosaik-mcp erneut gesendet (solange das Senden nicht gestoppt ist und der Tarif MCP Agent ist); webhook list zeigt, was übrig ist.", "{} eventos apartados se reenviarán por el mosaik-mcp en marcha (mientras los envíos no estén detenidos y el plan sea MCP Agent); webhook list muestra lo que queda.", "{} eventi messi da parte verranno reinviati dal mosaik-mcp in esecuzione (finché gli invii non sono fermati e il piano è MCP Agent); webhook list mostra cosa resta.", "{} eventos postos de lado serão reenviados pelo mosaik-mcp em execução (enquanto os envios não estiverem parados e o plano for MCP Agent); webhook list mostra o que falta."]),
    ("Test event delivered (the address answered 2xx).", ["Événement de test livré (l'adresse a répondu 2xx).", "Testereignis zugestellt (die Adresse antwortete mit 2xx).", "Evento de prueba entregado (la dirección respondió 2xx).", "Evento di prova consegnato (l'indirizzo ha risposto 2xx).", "Evento de teste entregue (o endereço respondeu 2xx)."]),
    ("Sending is stopped: no webhook request goes out until it is resumed (mosaik-mcp resume).", ["Les envois sont arrêtés : aucune requête webhook ne part avant la reprise (mosaik-mcp resume).", "Das Senden ist gestoppt: keine Webhook-Anfrage geht raus, bis es fortgesetzt wird (mosaik-mcp resume).", "Los envíos están detenidos: ninguna petición webhook sale hasta reanudarlos (mosaik-mcp resume).", "Gli invii sono fermati: nessuna richiesta webhook parte finché non vengono ripresi (mosaik-mcp resume).", "Os envios estão parados: nenhum pedido webhook sai até serem retomados (mosaik-mcp resume)."]),
    ("Where do you want to sign in to {}?", ["Où voulez-vous vous connecter à {} ?", "Wo möchten Sie sich bei {} anmelden?", "¿Dónde quieres iniciar sesión en {}?", "Dove vuoi accedere a {}?", "Onde quer iniciar sessão em {}?"]),
    ("in {} (restart them)", ["dans {} (redémarrez-les)", "in {} (neu starten)", "en {} (reinícialos)", "in {} (riavviali)", "em {} (reinicie-os)"]),
    ("connected: {}", ["connecté : {}", "verbunden: {}", "conectado: {}", "collegato: {}", "ligado: {}"]),
    ("Not quite ready: {} didn't work (see above). mosaik-mcp doctor shows what's left.", ["Pas tout à fait prêt : {} n'a pas abouti (voir plus haut). mosaik-mcp doctor montre ce qui reste.", "Noch nicht ganz bereit: {} hat nicht geklappt (siehe oben). mosaik-mcp doctor zeigt, was fehlt.", "Aún no está listo: {} no funcionó (mira arriba). mosaik-mcp doctor muestra lo que falta.", "Non ancora pronto: {} non ha funzionato (vedi sopra). mosaik-mcp doctor mostra cosa manca.", "Ainda não está pronto: {} não funcionou (veja acima). mosaik-mcp doctor mostra o que falta."]),
    ("setup asks questions: run it in a terminal, or run setup --yes to take the simple choices.", ["setup pose des questions : lancez-le dans un terminal, ou lancez setup --yes pour prendre les choix simples.", "setup stellt Fragen: Starten Sie es in einem Terminal oder mit setup --yes für die einfachen Einstellungen.", "setup hace preguntas: ejecútalo en un terminal, o ejecuta setup --yes para tomar las opciones simples.", "setup fa domande: avvialo in un terminale, o esegui setup --yes per le scelte semplici.", "o setup faz perguntas: execute-o num terminal, ou execute setup --yes para as escolhas simples."]),
    ("Almost ready: add Mosaik to your AI app (see above), then ask it \"What did I miss today?\".", ["Presque prêt : ajoutez Mosaik à votre appli d'IA (voir plus haut), puis demandez-lui « Qu'est-ce que j'ai manqué aujourd'hui ? ».", "Fast fertig: Fügen Sie Mosaik Ihrer KI-App hinzu (siehe oben) und fragen Sie dann „Was habe ich heute verpasst?“.", "Casi listo: añade Mosaik a tu app de IA (mira arriba) y pregúntale «¿Qué me he perdido hoy?».", "Quasi pronto: aggiungi Mosaik alla tua app di IA (vedi sopra), poi chiedile «Cosa mi sono perso oggi?».", "Quase pronto: adicione o Mosaik à sua app de IA (veja acima) e pergunte-lhe «O que perdi hoje?»."]),
    ("Restart your AI app, then ask it: \"What did I miss today?\" or \"Who haven't I answered this week?\"", ["Redémarrez votre appli d'IA, puis demandez-lui : « Qu'est-ce que j'ai manqué aujourd'hui ? » ou « À qui n'ai-je pas répondu cette semaine ? »", "Starten Sie Ihre KI-App neu und fragen Sie: „Was habe ich heute verpasst?“ oder „Wem habe ich diese Woche nicht geantwortet?“", "Reinicia tu app de IA y pregúntale: «¿Qué me he perdido hoy?» o «¿A quién no he respondido esta semana?»", "Riavvia la tua app di IA, poi chiedile: «Cosa mi sono perso oggi?» o «A chi non ho risposto questa settimana?»", "Reinicie a sua app de IA e pergunte-lhe: «O que perdi hoje?» ou «A quem não respondi esta semana?»"]),
    ("No command runs when a call rings.", ["Aucune commande n'est lancée quand un appel sonne.", "Kein Befehl läuft, wenn ein Anruf klingelt.", "Ningún comando se ejecuta cuando suena una llamada.", "Nessun comando parte quando squilla una chiamata.", "Nenhum comando é executado quando uma chamada toca."]),
    ("This command will run each time a call rings, while mosaik-mcp runs. Try it: mosaik-mcp wake test", ["Cette commande sera lancée à chaque appel qui sonne, tant que mosaik-mcp tourne. Pour l'essayer : mosaik-mcp wake test", "Dieser Befehl läuft bei jedem klingelnden Anruf, solange mosaik-mcp läuft. Ausprobieren: mosaik-mcp wake test", "Este comando se ejecutará cada vez que suene una llamada, mientras mosaik-mcp funcione. Pruébalo: mosaik-mcp wake test", "Questo comando partirà a ogni chiamata che squilla, finché mosaik-mcp è attivo. Per provarlo: mosaik-mcp wake test", "Este comando será executado sempre que uma chamada tocar, enquanto o mosaik-mcp estiver ativo. Para testar: mosaik-mcp wake test"]),
    ("discovery pack: trial sends left", ["pack découverte : envois d'essai restants", "Startpaket: verbleibende Test-Nachrichten", "pack de descubrimiento: envíos de prueba restantes", "pacchetto di prova: invii di prova rimasti", "pacote de descoberta: envios de teste restantes"]),
    ("discovery pack: trial calls left", ["pack découverte : appels d'essai restants", "Startpaket: verbleibende Testanrufe", "pack de descubrimiento: llamadas de prueba restantes", "pacchetto di prova: chiamate di prova rimaste", "pacote de descoberta: chamadas de teste restantes"]),
    ("discovery pack: trial runs left", ["pack découverte : déclenchements d'essai restants", "Startpaket: verbleibende Testläufe", "pack de descubrimiento: ejecuciones de prueba restantes", "pacchetto di prova: esecuzioni di prova rimaste", "pacote de descoberta: execuções de teste restantes"]),
    ("reading, search, media, local transcription", ["lecture, recherche, médias, transcription locale", "Lesen, Suche, Medien, lokale Transkription", "lectura, búsqueda, multimedia, transcripción local", "lettura, ricerca, media, trascrizione locale", "leitura, busca, mídia, transcrição local"]),
    ("no limit", ["sans limite", "ohne Limit", "sin límite", "senza limiti", "sem limite"]),
    ("more", ["plus", "mehr", "más", "di più", "mais"]),
    ("MCP Pro or MCP Agent, 7 days free: mosaik-mcp upgrade", ["MCP Pro ou MCP Agent, 7 jours gratuits : mosaik-mcp upgrade", "MCP Pro oder MCP Agent, 7 Tage gratis: mosaik-mcp upgrade", "MCP Pro o MCP Agent, 7 días gratis: mosaik-mcp upgrade", "MCP Pro o MCP Agent, 7 giorni gratis: mosaik-mcp upgrade", "MCP Pro ou MCP Agent, 7 dias grátis: mosaik-mcp upgrade"]),
    ("renewed until", ["renouvelée jusqu'au", "verlängert bis", "renovado hasta", "rinnovato fino al", "renovado até"]),
    ("payment page waiting", ["page de paiement en attente", "Zahlungsseite wartet", "página de pago pendiente", "pagina di pagamento in attesa", "página de pagamento pendente"]),
    ("{} (mosaik-mcp upgrade opens it again)", ["{} (mosaik-mcp upgrade la rouvre)", "{} (mosaik-mcp upgrade öffnet sie wieder)", "{} (mosaik-mcp upgrade la vuelve a abrir)", "{} (mosaik-mcp upgrade la riapre)", "{} (mosaik-mcp upgrade a abre de novo)"]),
    ("Voice (calls and voice notes)", ["Voix (appels et messages vocaux)", "Stimme (Anrufe und Sprachnachrichten)", "Voz (llamadas y notas de voz)", "Voce (chiamate e messaggi vocali)", "Voz (chamadas e mensagens de voz)"]),
    ("local transcription (whisper)", ["transcription locale (whisper)", "lokale Transkription (whisper)", "transcripción local (whisper)", "trascrizione locale (whisper)", "transcrição local (whisper)"]),
    ("model {} installed", ["modèle {} installé", "Modell {} installiert", "modelo {} instalado", "modello {} installato", "modelo {} instalado"]),
    ("no model yet: mosaik-mcp whisper install base (60 MB)", ["pas encore de modèle : mosaik-mcp whisper install base (60 Mo)", "noch kein Modell: mosaik-mcp whisper install base (60 MB)", "aún no hay modelo: mosaik-mcp whisper install base (60 MB)", "ancora nessun modello: mosaik-mcp whisper install base (60 MB)", "ainda sem modelo: mosaik-mcp whisper install base (60 MB)"]),
    ("speech to text", ["voix vers texte", "Sprache zu Text", "voz a texto", "voce a testo", "voz para texto"]),
    ("text to speech", ["texte vers voix", "Text zu Sprache", "texto a voz", "testo a voce", "texto para voz"]),
    (", API key {}", [", clé d'API {}", ", API-Schlüssel {}", ", clave de API {}", ", chiave API {}", ", chave de API {}"]),
    ("set in this environment", ["définie dans cet environnement", "in dieser Umgebung gesetzt", "definida en este entorno", "impostata in questo ambiente", "definida neste ambiente"]),
    ("not set in this environment", ["non définie dans cet environnement", "in dieser Umgebung nicht gesetzt", "no definida en este entorno", "non impostata in questo ambiente", "não definida neste ambiente"]),
    ("Safety", ["Sécurité", "Sicherheit", "Seguridad", "Sicurezza", "Segurança"]),
    ("stop switch", ["interrupteur d'arrêt", "Notschalter", "interruptor de parada", "interruttore di arresto", "botão de parada"]),
    ("ON — {} (mosaik-mcp resume)", ["ACTIVÉ — {} (mosaik-mcp resume)", "AN — {} (mosaik-mcp resume)", "ACTIVADO — {} (mosaik-mcp resume)", "ATTIVO — {} (mosaik-mcp resume)", "ATIVADO — {} (mosaik-mcp resume)"]),
    ("off (mosaik-mcp panic stops everything)", ["désactivé (mosaik-mcp panic arrête tout)", "aus (mosaik-mcp panic stoppt alles)", "desactivado (mosaik-mcp panic lo detiene todo)", "disattivato (mosaik-mcp panic ferma tutto)", "desativado (mosaik-mcp panic para tudo)"]),
    ("send limits", ["limites d'envoi", "Sendelimits", "límites de envío", "limiti di invio", "limites de envio"]),
    ("UNREADABLE, nothing is sent: {} (mosaik-mcp limits reset keeps it as limits.json.bad)", ["ILLISIBLES, rien n'est envoyé : {} (mosaik-mcp limits reset le garde sous limits.json.bad)", "UNLESBAR, es wird nichts gesendet: {} (mosaik-mcp limits reset behält sie als limits.json.bad)", "ILEGIBLES, no se envía nada: {} (mosaik-mcp limits reset lo guarda como limits.json.bad)", "ILLEGGIBILI, non viene inviato nulla: {} (mosaik-mcp limits reset lo conserva come limits.json.bad)", "ILEGÍVEIS, nada é enviado: {} (mosaik-mcp limits reset o guarda como limits.json.bad)"]),
    ("OFF (mosaik-mcp limits on)", ["DÉSACTIVÉES (mosaik-mcp limits on)", "AUS (mosaik-mcp limits on)", "DESACTIVADOS (mosaik-mcp limits on)", "DISATTIVATI (mosaik-mcp limits on)", "DESATIVADOS (mosaik-mcp limits on)"]),
    ("on, per network and account", ["actives, par réseau et par compte", "an, pro Netzwerk und Konto", "activados, por red y por cuenta", "attivi, per rete e per account", "ativados, por rede e por conta"]),
    ("messages {}/h {}/day · calls {}/h {}/day · broadcast {}/h · new chats {}/h · reactions {}/h", ["messages {}/h {}/jour · appels {}/h {}/jour · diffusion {}/h · nouvelles discussions {}/h · réactions {}/h", "Nachrichten {}/h {}/Tag · Anrufe {}/h {}/Tag · Broadcast {}/h · neue Chats {}/h · Reaktionen {}/h", "mensajes {}/h {}/día · llamadas {}/h {}/día · difusión {}/h · chats nuevos {}/h · reacciones {}/h", "messaggi {}/h {}/giorno · chiamate {}/h {}/giorno · broadcast {}/h · nuove chat {}/h · reazioni {}/h", "mensagens {}/h {}/dia · chamadas {}/h {}/dia · transmissão {}/h · novas conversas {}/h · reações {}/h"]),
    ("(the others: mosaik-mcp limits)", ["(les autres : mosaik-mcp limits)", "(die anderen: mosaik-mcp limits)", "(las demás: mosaik-mcp limits)", "(le altre: mosaik-mcp limits)", "(as outras: mosaik-mcp limits)"]),
    ("asking you first (calls, broadcasts, deletions)", ["vous demander d'abord (appels, diffusions, suppressions)", "dich zuerst fragen (Anrufe, Broadcasts, Löschungen)", "preguntarte antes (llamadas, difusiones, borrados)", "chiederti prima (chiamate, broadcast, eliminazioni)", "perguntar antes (chamadas, transmissões, exclusões)"]),
    ("strict: refused when the app can't ask", ["strict : refusé quand l'appli ne sait pas demander", "strict: abgelehnt, wenn die App nicht fragen kann", "strict: se rechaza cuando la app no puede preguntar", "strict: rifiutato quando l'app non può chiedere", "strict: recusado quando o app não puder perguntar"]),
    ("off", ["désactivé", "aus", "desactivado", "disattivato", "desativado"]),
    ("auto: when the app can ask (mosaik-mcp limits set confirm strict to require it)", ["auto : quand l'appli sait demander (mosaik-mcp limits set confirm strict pour l'exiger)", "auto: wenn die App fragen kann (mosaik-mcp limits set confirm strict, um es zu verlangen)", "auto: cuando la app puede preguntar (mosaik-mcp limits set confirm strict para exigirlo)", "auto: quando l'app può chiedere (mosaik-mcp limits set confirm strict per renderlo obbligatorio)", "auto: quando o app pode perguntar (mosaik-mcp limits set confirm strict para exigir)"]),
    ("AI calls", ["appels de l'IA", "KI-Anrufe", "llamadas de la IA", "chiamate dell'IA", "chamadas da IA"]),
    ("hung up after {} min, or {} s without a voice (0: never); Free's trial calls after 90 s", ["raccrochés après {} min, ou {} s sans voix (0 : jamais) ; les appels d'essai de Free après 90 s", "aufgelegt nach {} min oder {} s ohne Stimme (0: nie); die Testanrufe von Free nach 90 s", "se cortan tras {} min, o {} s sin voz (0: nunca); las llamadas de prueba de Free tras 90 s", "chiuse dopo {} min, o {} s senza voce (0: mai); le chiamate di prova di Free dopo 90 s", "encerradas após {} min, ou {} s sem voz (0: nunca); as chamadas de teste do Free após 90 s"]),
    ("tool profile", ["profil d'outils", "Werkzeugprofil", "perfil de herramientas", "profilo strumenti", "perfil de ferramentas"]),
    ("full (all tools)", ["full (tous les outils)", "full (alle Werkzeuge)", "full (todas las herramientas)", "full (tutti gli strumenti)", "full (todas as ferramentas)"]),
    ("HTTP access tokens", ["jetons d'accès HTTP", "HTTP-Zugriffstokens", "tokens de acceso HTTP", "token di accesso HTTP", "tokens de acesso HTTP"]),
    ("{} named (mosaik-mcp token list); main token {}", ["{} nommés (mosaik-mcp token list) ; jeton principal {}", "{} benannte (mosaik-mcp token list); Haupttoken {}", "{} con nombre (mosaik-mcp token list); token principal {}", "{} con nome (mosaik-mcp token list); token principale {}", "{} nomeados (mosaik-mcp token list); token principal {}"]),
    ("created", ["créé", "erstellt", "creado", "creato", "criado"]),
    ("created at the first `http`", ["créé au premier `http`", "wird beim ersten `http` erstellt", "se crea en el primer `http`", "creato al primo `http`", "criado no primeiro `http`"]),
    ("Add it to an AI app", ["L'ajouter à une appli d'IA", "Zu einer KI-App hinzufügen", "Añadirlo a una app de IA", "Aggiungerlo a un'app di IA", "Adicionar a um app de IA"]),
    ("  Over HTTP (a server, ChatGPT, n8n):", ["  En HTTP (un serveur, ChatGPT, n8n) :", "  Über HTTP (ein Server, ChatGPT, n8n):", "  Por HTTP (un servidor, ChatGPT, n8n):", "  Via HTTP (un server, ChatGPT, n8n):", "  Via HTTP (um servidor, ChatGPT, n8n):"]),
    ("    then: {}", ["    puis : {}", "    dann: {}", "    después: {}", "    poi: {}", "    depois: {}"]),
    ("    (the token is printed when `http` starts; give each tool its own: mosaik-mcp token create <name>)", ["    (le jeton s'affiche au démarrage de `http` ; donnez à chaque outil le sien : mosaik-mcp token create <name>)", "    (das Token wird beim Start von `http` angezeigt; gib jedem Werkzeug sein eigenes: mosaik-mcp token create <name>)", "    (el token se muestra al iniciar `http`; da a cada herramienta el suyo: mosaik-mcp token create <name>)", "    (il token viene mostrato all'avvio di `http`; dai a ogni strumento il suo: mosaik-mcp token create <name>)", "    (o token aparece quando `http` inicia; dê a cada ferramenta o seu: mosaik-mcp token create <name>)"]),
    ("Help: {} (post the output of mosaik-mcp doctor --share: without your account names and folders)", ["Aide : {} (publiez le résultat de mosaik-mcp doctor --share : sans les noms de vos comptes ni vos dossiers)", "Hilfe: {} (poste die Ausgabe von mosaik-mcp doctor --share: ohne deine Kontonamen und Ordner)", "Ayuda: {} (publica el resultado de mosaik-mcp doctor --share: sin los nombres de tus cuentas ni tus carpetas)", "Aiuto: {} (pubblica il risultato di mosaik-mcp doctor --share: senza i nomi dei tuoi account né le cartelle)", "Ajuda: {} (publique o resultado de mosaik-mcp doctor --share: sem os nomes das suas contas nem pastas)"]),

    // account.rs: the rows
    ("MCP plan", ["Offre MCP", "MCP-Tarif", "Plan MCP", "Piano MCP", "Plano MCP"]),
    ("App plan", ["Offre de l'appli", "App-Tarif", "Plan de la app", "Piano dell'app", "Plano do app"]),
    ("Status", ["État", "Status", "Estado", "Stato", "Status"]),
    ("Price", ["Prix", "Preis", "Precio", "Prezzo", "Preço"]),
    ("Next payment", ["Prochain paiement", "Nächste Zahlung", "Próximo pago", "Prossimo pagamento", "Próximo pagamento"]),
    ("Account email", ["E-mail du compte", "Konto-E-Mail", "Correo de la cuenta", "E-mail dell'account", "E-mail da conta"]),
    ("Devices", ["Appareils", "Geräte", "Dispositivos", "Dispositivi", "Dispositivos"]),
    ("Licence key", ["Clé de licence", "Lizenzschlüssel", "Clave de licencia", "Chiave di licenza", "Chave de licença"]),
    ("Manage", ["Gérer", "Verwalten", "Gestionar", "Gestisci", "Gerenciar"]),
    ("Note", ["Remarque", "Hinweis", "Nota", "Nota", "Observação"]),
    ("Upgrade", ["Passer à une offre", "Upgrade", "Mejorar", "Passa a un piano", "Fazer upgrade"]),

    // account.rs: the subscription in words
    ("{} ({}): {}/month {}, then {}/month{}, until {}", ["{} ({}) : {}/mois {}, puis {}/mois{}, jusqu'au {}", "{} ({}): {}/Monat {}, danach {}/Monat{}, bis {}", "{} ({}): {}/mes {}, después {}/mes{}, hasta el {}", "{} ({}): {}/mese {}, poi {}/mese{}, fino al {}", "{} ({}): {}/mês {}, depois {}/mês{}, até {}"]),
    ("Launch offer", ["Offre de lancement", "Einführungsangebot", "Oferta de lanzamiento", "Offerta di lancio", "Oferta de lançamento"]),
    ("Offer", ["Offre", "Angebot", "Oferta", "Offerta", "Oferta"]),
    ("for the first month", ["le premier mois", "im ersten Monat", "el primer mes", "il primo mese", "no primeiro mês"]),
    ("for the first {} months", ["les {} premiers mois", "in den ersten {} Monaten", "los primeros {} meses", "i primi {} mesi", "nos primeiros {} meses"]),
    (" ({} days free first)", [" ({} jours gratuits d'abord)", " (zuerst {} Tage gratis)", " ({} días gratis primero)", " (prima {} giorni gratis)", " ({} dias grátis primeiro)"]),
    ("ended: refunded or disputed", ["terminé : remboursé ou contesté", "beendet: erstattet oder angefochten", "finalizado: reembolsado o impugnado", "terminato: rimborsato o contestato", "encerrado: reembolsado ou contestado"]),
    ("free trial until {}, cancelled: nothing will be charged, it ends then", ["essai gratuit jusqu'au {}, résilié : rien ne sera prélevé, il s'arrête à cette date", "kostenloser Test bis {}, gekündigt: Es wird nichts abgebucht, er endet dann", "prueba gratis hasta el {}, cancelada: no se cobrará nada, termina ese día", "prova gratuita fino al {}, disdetta: non verrà addebitato nulla, termina quel giorno", "teste grátis até {}, cancelado: nada será cobrado, ele termina nessa data"]),
    ("free trial until {}", ["essai gratuit jusqu'au {}", "kostenloser Test bis {}", "prueba gratis hasta el {}", "prova gratuita fino al {}", "teste grátis até {}"]),
    ("active, cancelled: ends on {} (nothing more will be charged)", ["actif, résilié : se termine le {} (plus rien ne sera prélevé)", "aktiv, gekündigt: endet am {} (es wird nichts mehr abgebucht)", "activo, cancelado: termina el {} (no se cobrará nada más)", "attivo, disdetto: termina il {} (non verrà addebitato altro)", "ativo, cancelado: termina em {} (nada mais será cobrado)"]),
    ("active", ["actif", "aktiv", "activo", "attivo", "ativo"]),
    ("active, renews on {}", ["actif, renouvelé le {}", "aktiv, verlängert sich am {}", "activo, se renueva el {}", "attivo, si rinnova il {}", "ativo, renova em {}"]),
    ("payment failed: Stripe will try the card again; update it on the Stripe page (mosaik-mcp manage)", ["paiement échoué : Stripe réessaiera la carte ; mettez-la à jour sur la page Stripe (mosaik-mcp manage)", "Zahlung fehlgeschlagen: Stripe versucht die Karte erneut; aktualisiere sie auf der Stripe-Seite (mosaik-mcp manage)", "pago fallido: Stripe volverá a intentar con la tarjeta; actualízala en la página de Stripe (mosaik-mcp manage)", "pagamento non riuscito: Stripe riproverà con la carta; aggiornala sulla pagina Stripe (mosaik-mcp manage)", "pagamento falhou: o Stripe vai tentar o cartão de novo; atualize-o na página do Stripe (mosaik-mcp manage)"]),
    ("ended", ["terminé", "beendet", "finalizado", "terminato", "encerrado"]),
    ("ended on {}", ["terminé le {}", "beendet am {}", "finalizado el {}", "terminato il {}", "encerrado em {}"]),
    ("waiting for the first payment", ["en attente du premier paiement", "wartet auf die erste Zahlung", "esperando el primer pago", "in attesa del primo pagamento", "aguardando o primeiro pagamento"]),
    ("trial (beta code) until {}", ["essai (code bêta) jusqu'au {}", "Test (Beta-Code) bis {}", "prueba (código beta) hasta el {}", "prova (codice beta) fino al {}", "teste (código beta) até {}"]),
    ("about {} on {}", ["environ {} le {}", "etwa {} am {}", "unos {} el {}", "circa {} il {}", "cerca de {} em {}"]),
    (" until {}", [" jusqu'au {}", " bis {}", " hasta el {}", " fino al {}", " até {}"]),
    ("{} of {}", ["{} sur {}", "{} von {}", "{} de {}", "{} su {}", "{} de {}"]),
    ("Mosaik App Premium (included)", ["Mosaik App Premium (inclus)", "Mosaik App Premium (inklusive)", "Mosaik App Premium (incluido)", "Mosaik App Premium (incluso)", "Mosaik App Premium (incluído)"]),
    ("none", ["aucune", "keiner", "ninguno", "nessuno", "nenhum"]),
    ("Too many requests from this connection today: try again tomorrow.", ["Trop de demandes depuis cette connexion aujourd'hui : réessayez demain.", "Zu viele Anfragen von dieser Verbindung heute: Versuche es morgen wieder.", "Demasiadas solicitudes desde esta conexión hoy: inténtalo mañana.", "Troppe richieste da questa connessione oggi: riprova domani.", "Pedidos demais desta conexão hoje: tente de novo amanhã."]),
    ("The licence server doesn't know this key (removed, refunded or mistyped). `mosaik-mcp account` shows the key on the computer that bought the plan: mosaik-mcp activate <key>. Or a new plan: mosaik-mcp upgrade.",
     ["Le serveur de licences ne connaît pas cette clé (retirée, remboursée ou mal tapée). `mosaik-mcp account` affiche la clé sur l'ordinateur qui a pris l'offre : mosaik-mcp activate <clé>. Ou une nouvelle offre : mosaik-mcp upgrade.",
      "Der Lizenzserver kennt diesen Schlüssel nicht (entfernt, erstattet oder vertippt). `mosaik-mcp account` zeigt den Schlüssel auf dem Computer, der den Tarif gekauft hat: mosaik-mcp activate <Schlüssel>. Oder ein neuer Tarif: mosaik-mcp upgrade.",
      "El servidor de licencias no conoce esta clave (retirada, reembolsada o mal escrita). `mosaik-mcp account` muestra la clave en el ordenador que contrató el plan: mosaik-mcp activate <clave>. O un plan nuevo: mosaik-mcp upgrade.",
      "Il server delle licenze non conosce questa chiave (rimossa, rimborsata o digitata male). `mosaik-mcp account` mostra la chiave sul computer che ha acquistato il piano: mosaik-mcp activate <chiave>. Oppure un nuovo piano: mosaik-mcp upgrade.",
      "O servidor de licenças não conhece esta chave (removida, reembolsada ou digitada errado). `mosaik-mcp account` mostra a chave no computador que contratou o plano: mosaik-mcp activate <chave>. Ou um novo plano: mosaik-mcp upgrade."]),
    ("This computer isn't on the licence (never activated here, or another device took its place; 3 at most): mosaik-mcp activate <key> adds it.",
     ["Cet ordinateur n'est pas sur la licence (jamais activée ici, ou un autre appareil a pris sa place ; 3 au plus) : mosaik-mcp activate <clé> l'ajoute.",
      "Dieser Computer ist nicht auf der Lizenz (hier nie aktiviert, oder ein anderes Gerät hat seinen Platz eingenommen; höchstens 3): mosaik-mcp activate <Schlüssel> fügt ihn hinzu.",
      "Este ordenador no está en la licencia (nunca se activó aquí, u otro dispositivo ocupó su lugar; 3 como máximo): mosaik-mcp activate <clave> lo añade.",
      "Questo computer non è nella licenza (mai attivata qui, oppure un altro dispositivo ha preso il suo posto; 3 al massimo): mosaik-mcp activate <chiave> lo aggiunge.",
      "Este computador não está na licença (nunca ativada aqui, ou outro dispositivo ocupou o lugar dele; 3 no máximo): mosaik-mcp activate <chave> o adiciona."]),
    ("The licence server can't be reached right now (offline?): here is what this computer knows. Try again once you're connected.",
     ["Le serveur de licences est injoignable pour le moment (hors ligne ?) : voici ce que sait cet ordinateur. Réessayez une fois connecté.",
      "Der Lizenzserver ist gerade nicht erreichbar (offline?): Hier steht, was dieser Computer weiß. Versuche es erneut, sobald du verbunden bist.",
      "No se puede contactar con el servidor de licencias ahora mismo (¿sin conexión?): esto es lo que sabe este ordenador. Inténtalo de nuevo cuando estés conectado.",
      "Il server delle licenze non è raggiungibile al momento (offline?): ecco cosa sa questo computer. Riprova quando sei connesso.",
      "O servidor de licenças está inacessível agora (sem conexão?): isto é o que este computador sabe. Tente de novo quando estiver conectado."]),
    ("The licence server answered: {}", ["Le serveur de licences a répondu : {}", "Der Lizenzserver antwortete: {}", "El servidor de licencias respondió: {}", "Il server delle licenze ha risposto: {}", "O servidor de licenças respondeu: {}"]),
    ("no paid plan on this computer", ["aucune offre payante sur cet ordinateur", "kein bezahlter Tarif auf diesem Computer", "ningún plan de pago en este ordenador", "nessun piano a pagamento su questo computer", "nenhum plano pago neste computador"]),
    ("mosaik-mcp upgrade (MCP Pro or MCP Agent, 7 days free), or the plan tool with action buy", ["mosaik-mcp upgrade (MCP Pro ou MCP Agent, 7 jours gratuits), ou l'outil plan avec l'action buy", "mosaik-mcp upgrade (MCP Pro oder MCP Agent, 7 Tage gratis), oder das Werkzeug plan mit der Aktion buy", "mosaik-mcp upgrade (MCP Pro o MCP Agent, 7 días gratis), o la herramienta plan con la acción buy", "mosaik-mcp upgrade (MCP Pro o MCP Agent, 7 giorni gratis), o lo strumento plan con l'azione buy", "mosaik-mcp upgrade (MCP Pro ou MCP Agent, 7 dias grátis), ou a ferramenta plan com a ação buy"]),
    ("Paid on another computer or in the app? mosaik-mcp activate <licence key> (`mosaik-mcp account` shows it on the computer that bought the plan).", ["Payé sur un autre ordinateur ou dans l'appli ? mosaik-mcp activate <clé de licence> (`mosaik-mcp account` l'affiche sur l'ordinateur qui a pris l'offre).", "Auf einem anderen Computer oder in der App bezahlt? mosaik-mcp activate <Lizenzschlüssel> (`mosaik-mcp account` zeigt ihn auf dem Computer, der den Tarif gekauft hat).", "¿Pagaste en otro ordenador o en la app? mosaik-mcp activate <clave de licencia> (`mosaik-mcp account` la muestra en el ordenador que contrató el plan).", "Hai pagato su un altro computer o nell'app? mosaik-mcp activate <chiave di licenza> (`mosaik-mcp account` la mostra sul computer che ha acquistato il piano).", "Pagou em outro computador ou no app? mosaik-mcp activate <chave de licença> (`mosaik-mcp account` mostra-a no computador que contratou o plano)."]),
    ("The licence server couldn't reach Stripe just now: this is the state it last saw.", ["Le serveur de licences n'a pas pu joindre Stripe à l'instant : voici le dernier état qu'il a vu.", "Der Lizenzserver konnte Stripe gerade nicht erreichen: Das ist der zuletzt bekannte Stand.", "El servidor de licencias no pudo contactar con Stripe hace un momento: este es el último estado que vio.", "Il server delle licenze non è riuscito a raggiungere Stripe poco fa: questo è l'ultimo stato che ha visto.", "O servidor de licenças não conseguiu se conectar ao Stripe agora: este é o último estado que ele viu."]),
    ("the Stripe page (card, cancellation, invoices): mosaik-mcp manage, or the plan tool with action manage", ["la page Stripe (carte, résiliation, factures) : mosaik-mcp manage, ou l'outil plan avec l'action manage", "die Stripe-Seite (Karte, Kündigung, Rechnungen): mosaik-mcp manage, oder das Werkzeug plan mit der Aktion manage", "la página de Stripe (tarjeta, cancelación, facturas): mosaik-mcp manage, o la herramienta plan con la acción manage", "la pagina Stripe (carta, disdetta, fatture): mosaik-mcp manage, o lo strumento plan con l'azione manage", "a página do Stripe (cartão, cancelamento, faturas): mosaik-mcp manage, ou a ferramenta plan com a ação manage"]),
    ("works on this computer until {} without the server (renewed whenever it is online)", ["fonctionne sur cet ordinateur jusqu'au {} sans le serveur (renouvelée à chaque passage en ligne)", "funktioniert auf diesem Computer bis {} ohne den Server (wird verlängert, sobald er online ist)", "funciona en este ordenador hasta el {} sin el servidor (se renueva cada vez que hay conexión)", "funziona su questo computer fino al {} senza il server (si rinnova ogni volta che è online)", "funciona neste computador até {} sem o servidor (renovada sempre que estiver online)"]),
    ("not active here: {}", ["inactive ici : {}", "hier nicht aktiv: {}", "no activo aquí: {}", "non attivo qui: {}", "não ativo aqui: {}"]),
    ("No paid plan on this computer: nothing to manage (mosaik-mcp upgrade).", ["Aucune offre payante sur cet ordinateur : rien à gérer (mosaik-mcp upgrade).", "Kein bezahlter Tarif auf diesem Computer: nichts zu verwalten (mosaik-mcp upgrade).", "Ningún plan de pago en este ordenador: nada que gestionar (mosaik-mcp upgrade).", "Nessun piano a pagamento su questo computer: niente da gestire (mosaik-mcp upgrade).", "Nenhum plano pago neste computador: nada para gerenciar (mosaik-mcp upgrade)."]),

    // server.rs: asked through the AI app before a call, a broadcast, a post or a deletion
    ("Let the AI call {}? It will speak and listen as your assistant.", ["Laisser l'IA appeler {} ? Elle parlera et écoutera en tant que votre assistant.", "Die KI {} anrufen lassen? Sie spricht und hört als dein Assistent zu.", "¿Dejar que la IA llame a {}? Hablará y escuchará como tu asistente.", "Lasciare che l'IA chiami {}? Parlerà e ascolterà come tuo assistente.", "Deixar a IA ligar para {}? Ela vai falar e ouvir como sua assistente."]),
    ("Let the AI video call {}? It will speak and listen as your assistant.", ["Laisser l'IA faire un appel vidéo à {} ? Elle parlera et écoutera en tant que votre assistant.", "Die KI {} per Video anrufen lassen? Sie spricht und hört als dein Assistent zu.", "¿Dejar que la IA haga una videollamada a {}? Hablará y escuchará como tu asistente.", "Lasciare che l'IA videochiami {}? Parlerà e ascolterà come tuo assistente.", "Deixar a IA fazer uma chamada de vídeo para {}? Ela vai falar e ouvir como sua assistente."]),
    ("Let the AI send this to {} chats, one by one?", ["Laisser l'IA envoyer ceci à {} discussions, une par une ?", "Die KI das an {} Chats senden lassen, einen nach dem anderen?", "¿Dejar que la IA envíe esto a {} chats, uno por uno?", "Lasciare che l'IA invii questo a {} chat, una alla volta?", "Deixar a IA enviar isto para {} conversas, uma por uma?"]),
    ("Let the AI send this to 1 chat?", ["Laisser l'IA envoyer ceci à 1 discussion ?", "Die KI das an 1 Chat senden lassen?", "¿Dejar que la IA envíe esto a 1 chat?", "Lasciare che l'IA invii questo a 1 chat?", "Deixar a IA enviar isto para 1 conversa?"]),
    ("(a file)", ["(un fichier)", "(eine Datei)", "(un archivo)", "(un file)", "(um arquivo)"]),
    ("Let the AI post this publicly (a story, a status or a post)?", ["Laisser l'IA publier ceci publiquement (une story, un statut ou une publication) ?", "Die KI das öffentlich posten lassen (eine Story, einen Status oder einen Beitrag)?", "¿Dejar que la IA publique esto públicamente (una historia, un estado o una publicación)?", "Lasciare che l'IA pubblichi questo pubblicamente (una storia, uno stato o un post)?", "Deixar a IA publicar isto publicamente (um story, um status ou uma publicação)?"]),
    ("Let the AI delete this in {}? It can't be undone.", ["Laisser l'IA supprimer ceci dans {} ? C'est irréversible.", "Die KI das in {} löschen lassen? Das kann nicht rückgängig gemacht werden.", "¿Dejar que la IA borre esto en {}? No se puede deshacer.", "Lasciare che l'IA elimini questo in {}? Non si può annullare.", "Deixar a IA apagar isto em {}? Não dá para desfazer."]),
    ("this chat", ["cette discussion", "diesem Chat", "este chat", "questa chat", "esta conversa"]),
    // service.rs, main.rs daemon, doctor, setup: the background service
    ("Removed: mosaik-mcp no longer starts with your computer.",
     ["Supprimé : mosaik-mcp ne démarre plus avec votre ordinateur.", "Entfernt: mosaik-mcp startet nicht mehr mit deinem Computer.", "Eliminado: mosaik-mcp ya no se inicia con tu ordenador.", "Rimosso: mosaik-mcp non si avvia più con il tuo computer.", "Removido: o mosaik-mcp não inicia mais com o seu computador."]),
    ("No background service was installed for this data folder.",
     ["Aucun service en arrière-plan n'était installé pour ce dossier de données.", "Für diesen Datenordner war kein Hintergrunddienst installiert.", "No había ningún servicio en segundo plano instalado para esta carpeta de datos.", "Nessun servizio in background era installato per questa cartella di dati.", "Nenhum serviço em segundo plano estava instalado para esta pasta de dados."]),
    ("Couldn't install the background service: {}",
     ["Impossible d'installer le service en arrière-plan : {}", "Der Hintergrunddienst konnte nicht installiert werden: {}", "No se pudo instalar el servicio en segundo plano: {}", "Impossibile installare il servizio in background: {}", "Não foi possível instalar o serviço em segundo plano: {}"]),
    ("Background service installed ({}): mosaik-mcp starts with your computer and keeps your accounts connected.",
     ["Service en arrière-plan installé ({}) : mosaik-mcp démarre avec votre ordinateur et garde vos comptes connectés.", "Hintergrunddienst installiert ({}): mosaik-mcp startet mit deinem Computer und hält deine Konten verbunden.", "Servicio en segundo plano instalado ({}): mosaik-mcp se inicia con tu ordenador y mantiene tus cuentas conectadas.", "Servizio in background installato ({}): mosaik-mcp si avvia con il tuo computer e mantiene connessi i tuoi account.", "Serviço em segundo plano instalado ({}): o mosaik-mcp inicia com o seu computador e mantém suas contas conectadas."]),
    ("It runs while you are signed in. To keep it running when you are signed out: loginctl enable-linger (your system keyring may stay locked until you sign in; the service waits for it).",
     ["Il tourne tant que votre session est ouverte. Pour qu'il tourne aussi session fermée : loginctl enable-linger (le trousseau du système peut rester verrouillé jusqu'à votre connexion ; le service l'attend).", "Er läuft, solange du angemeldet bist. Damit er auch abgemeldet läuft: loginctl enable-linger (der Schlüsselbund des Systems kann bis zu deiner Anmeldung gesperrt bleiben; der Dienst wartet darauf).", "Funciona mientras tienes la sesión iniciada. Para que siga funcionando con la sesión cerrada: loginctl enable-linger (el llavero del sistema puede seguir bloqueado hasta que inicies sesión; el servicio lo espera).", "Funziona finché hai effettuato l'accesso. Per tenerlo attivo anche dopo la disconnessione: loginctl enable-linger (il portachiavi di sistema può restare bloccato finché non accedi; il servizio lo aspetta).", "Ele funciona enquanto você está conectado. Para mantê-lo funcionando com a sessão encerrada: loginctl enable-linger (o chaveiro do sistema pode continuar bloqueado até você entrar; o serviço espera por ele)."]),
    ("It starts when you sign in to Windows, without a window (a console may flash for a moment).",
     ["Il démarre à l'ouverture de votre session Windows, sans fenêtre (une console peut apparaître un instant).", "Er startet bei deiner Anmeldung in Windows, ohne Fenster (eine Konsole kann kurz aufblitzen).", "Se inicia cuando entras en Windows, sin ventana (puede aparecer una consola un instante).", "Si avvia quando accedi a Windows, senza finestra (una console può comparire per un istante).", "Ele inicia quando você entra no Windows, sem janela (um console pode aparecer por um instante)."]),
    ("Installed through npx: after an update, the next mosaik-mcp started by npx points the service at the new version by itself.",
     ["Installé via npx : après une mise à jour, le prochain mosaik-mcp lancé par npx fait pointer le service vers la nouvelle version de lui-même.", "Über npx installiert: Nach einem Update stellt der nächste von npx gestartete mosaik-mcp den Dienst von selbst auf die neue Version um.", "Instalado con npx: tras una actualización, el siguiente mosaik-mcp iniciado por npx apunta el servicio a la nueva versión por sí solo.", "Installato tramite npx: dopo un aggiornamento, il prossimo mosaik-mcp avviato da npx punta da solo il servizio alla nuova versione.", "Instalado pelo npx: depois de uma atualização, o próximo mosaik-mcp iniciado pelo npx aponta o serviço para a nova versão sozinho."]),
    ("{} needs a value.",
     ["{} attend une valeur.", "{} braucht einen Wert.", "{} necesita un valor.", "{} richiede un valore.", "{} precisa de um valor."]),
    ("Unknown option {}.",
     ["Option inconnue : {}.", "Unbekannte Option {}.", "Opción desconocida {}.", "Opzione sconosciuta {}.", "Opção desconhecida {}."]),
    ("Saved. Check it with: mosaik-mcp tool voice '{\"action\":\"test\"}'",
     ["Enregistré. Vérifiez avec : mosaik-mcp tool voice '{\"action\":\"test\"}'", "Gespeichert. Prüfen mit: mosaik-mcp tool voice '{\"action\":\"test\"}'", "Guardado. Compruébalo con: mosaik-mcp tool voice '{\"action\":\"test\"}'", "Salvato. Verificalo con: mosaik-mcp tool voice '{\"action\":\"test\"}'", "Salvo. Confira com: mosaik-mcp tool voice '{\"action\":\"test\"}'"]),
    ("model for answers (call agent, AI replies)",
     ["modèle pour les réponses (agent d'appel, réponses IA)", "Modell für Antworten (Anrufagent, KI-Antworten)", "modelo para las respuestas (agente de llamadas, respuestas IA)", "modello per le risposte (agente di chiamata, risposte IA)", "modelo para as respostas (agente de chamadas, respostas IA)"]),
    ("off (mosaik-mcp voice set ai <provider>)",
     ["désactivé (mosaik-mcp voice set ai <fournisseur>)", "aus (mosaik-mcp voice set ai <Anbieter>)", "desactivado (mosaik-mcp voice set ai <proveedor>)", "disattivato (mosaik-mcp voice set ai <fornitore>)", "desativado (mosaik-mcp voice set ai <provedor>)"]),
    ("check the keys",
     ["vérifier les clés", "Schlüssel prüfen", "comprobar las claves", "verificare le chiavi", "verificar as chaves"]),
    ("Send your messages, calls and account changes to {} as they happen?",
     ["Envoyer vos messages, appels et changements de compte à {} au fur et à mesure ?", "Deine Nachrichten, Anrufe und Kontoänderungen laufend an {} senden?", "¿Enviar tus mensajes, llamadas y cambios de cuenta a {} a medida que ocurren?", "Inviare i tuoi messaggi, chiamate e modifiche dell'account a {} man mano che avvengono?", "Enviar suas mensagens, chamadas e mudanças de conta para {} conforme acontecem?"]),
    ("In the European Union, the person called must know that they are speaking to an AI. Your message must say so; you are responsible for it.",
     ["Dans l'Union européenne, la personne appelée doit savoir qu'elle parle à une IA. Votre message doit le dire ; vous en êtes responsable.", "In der Europäischen Union muss die angerufene Person wissen, dass sie mit einer KI spricht. Deine Nachricht muss es sagen; du bist dafür verantwortlich.", "En la Unión Europea, la persona llamada debe saber que habla con una IA. Tu mensaje debe decirlo; eres responsable de ello.", "Nell'Unione europea, la persona chiamata deve sapere che sta parlando con un'IA. Il tuo messaggio deve dirlo; ne sei responsabile.", "Na União Europeia, a pessoa chamada deve saber que está falando com uma IA. Sua mensagem deve dizer isso; você é responsável por ela."]),
    ("Open the calls held by the AI with your own message, in place of the sentence that announces it? {}",
     ["Commencer les appels tenus par l'IA par votre propre message, à la place de la phrase qui l'annonce ? {}", "Die von der KI geführten Anrufe mit deiner eigenen Nachricht beginnen, anstelle des Satzes, der sie ankündigt? {}", "¿Empezar las llamadas que lleva la IA con tu propio mensaje, en lugar de la frase que la anuncia? {}", "Iniziare le chiamate gestite dall'IA con il tuo messaggio, al posto della frase che la annuncia? {}", "Começar as chamadas feitas pela IA com sua própria mensagem, no lugar da frase que a anuncia? {}"]),
    ("Let this rule send the messages it matches to {} as they arrive?",
     ["Laisser cette règle envoyer les messages concernés à {} dès leur arrivée ?", "Diese Regel die passenden Nachrichten bei Eingang an {} senden lassen?", "¿Dejar que esta regla envíe los mensajes que coincidan a {} en cuanto lleguen?", "Lasciare che questa regola invii i messaggi corrispondenti a {} appena arrivano?", "Deixar esta regra enviar as mensagens correspondentes para {} assim que chegarem?"]),
    ("Let this rule post publicly by itself (a story, a status or a post)?",
     ["Laisser cette règle publier d'elle-même publiquement (une story, un statut ou une publication) ?", "Diese Regel selbstständig öffentlich posten lassen (eine Story, einen Status oder einen Beitrag)?", "¿Dejar que esta regla publique por sí sola públicamente (una historia, un estado o una publicación)?", "Lasciare che questa regola pubblichi da sola pubblicamente (una storia, uno stato o un post)?", "Deixar esta regra publicar sozinha publicamente (um story, um status ou uma publicação)?"]),
    ("Let this rule send this to {} chats by itself, at {} on its days?",
     ["Laisser cette règle envoyer ceci d'elle-même à {} discussions, à {} les jours choisis ?", "Diese Regel das selbstständig an {} Chats senden lassen, um {} an ihren Tagen?", "¿Dejar que esta regla envíe esto por sí sola a {} chats, a las {} en sus días?", "Lasciare che questa regola invii questo da sola a {} chat, alle {} nei suoi giorni?", "Deixar esta regra enviar isto sozinha para {} conversas, às {} nos seus dias?"]),
    ("Webhook {} added: events go to {} from now on.",
     ["Webhook {} ajouté : les événements partent vers {} à partir de maintenant.", "Webhook {} hinzugefügt: Ereignisse gehen ab jetzt an {}.", "Webhook {} añadido: los eventos van a {} desde ahora.", "Webhook {} aggiunto: gli eventi vanno a {} da ora.", "Webhook {} adicionado: os eventos vão para {} a partir de agora."]),
    ("Its secret, shown only now (check X-Mosaik-Signature with it): {}",
     ["Son secret, affiché seulement maintenant (vérifiez X-Mosaik-Signature avec) : {}", "Sein Geheimnis, nur jetzt angezeigt (prüfe X-Mosaik-Signature damit): {}", "Su secreto, mostrado solo ahora (comprueba X-Mosaik-Signature con él): {}", "Il suo segreto, mostrato solo ora (verifica X-Mosaik-Signature con esso): {}", "Seu segredo, mostrado só agora (confira X-Mosaik-Signature com ele): {}"]),
    (" (optional, Enter to skip)", [" (facultatif, Entrée pour passer)", " (optional, Enter zum Überspringen)", " (opcional, Intro para omitir)", " (facoltativo, Invio per saltare)", " (opcional, Enter para saltar)"]),
    ("--data-dir is given twice with two different folders.", ["--data-dir est donné deux fois avec deux dossiers différents.", "--data-dir wurde zweimal mit zwei verschiedenen Ordnern angegeben.", "--data-dir se da dos veces con dos carpetas distintas.", "--data-dir è indicato due volte con due cartelle diverse.", "--data-dir é dado duas vezes com duas pastas diferentes."]),
    ("Sign in on the network's own page", ["Connexion sur la page du réseau", "Anmeldung auf der Seite des Netzwerks", "Inicio de sesión en la página de la red", "Accesso sulla pagina della rete", "Início de sessão na página da rede"]),
    ("A browser window opens on the network's login page: sign in as usual (codes and checks included); it closes by itself once you're in. Without a display, its session cookies are asked instead.", ["Une fenêtre de navigateur s'ouvre sur la page de connexion du réseau : connectez-vous comme d'habitude (codes et vérifications compris) ; elle se ferme d'elle-même une fois connecté. Sans écran, ses cookies de session sont demandés à la place.", "Ein Browserfenster öffnet sich auf der Anmeldeseite des Netzwerks: melde dich wie gewohnt an (Codes und Prüfungen inbegriffen); es schließt sich von selbst, sobald du drin bist. Ohne Bildschirm werden stattdessen die Sitzungs-Cookies abgefragt.", "Se abre una ventana del navegador en la página de inicio de sesión de la red: inicia sesión como siempre (códigos y verificaciones incluidos); se cierra sola cuando entras. Sin pantalla, se piden sus cookies de sesión.", "Si apre una finestra del browser sulla pagina di accesso della rete: accedi come al solito (codici e verifiche compresi); si chiude da sola una volta dentro. Senza schermo, vengono chiesti i cookie di sessione.", "Abre-se uma janela do navegador na página de início de sessão da rede: entre como de costume (códigos e verificações incluídos); fecha-se sozinha quando entrar. Sem ecrã, são pedidos os cookies de sessão."]),
    ("Session cookies (copied from your browser)", ["Cookies de session (copiés depuis votre navigateur)", "Sitzungs-Cookies (aus deinem Browser kopiert)", "Cookies de sesión (copiadas de tu navegador)", "Cookie di sessione (copiati dal tuo browser)", "Cookies de sessão (copiados do seu navegador)"]),
    ("Sign in to this network in your usual browser, then copy its session cookies (F12 → Application → Cookies): the page and the terminal say which ones.", ["Connectez-vous à ce réseau dans votre navigateur habituel, puis copiez ses cookies de session (F12 → Application → Cookies) : la page et le terminal disent lesquels.", "Melde dich in deinem gewohnten Browser bei diesem Netzwerk an und kopiere dann seine Sitzungs-Cookies (F12 → Anwendung → Cookies): Seite und Terminal sagen, welche.", "Inicia sesión en esta red en tu navegador habitual y copia sus cookies de sesión (F12 → Aplicación → Cookies): la página y el terminal dicen cuáles.", "Accedi a questa rete nel tuo browser abituale, poi copia i suoi cookie di sessione (F12 → Applicazione → Cookie): la pagina e il terminale dicono quali.", "Inicie sessão nesta rede no seu navegador habitual e copie os cookies de sessão (F12 → Aplicação → Cookies): a página e o terminal dizem quais."]),
    ("This trial couldn't be checked with Mosaik's licence server (no connection?). Nothing was sent: try again in a moment.", ["Cet essai n'a pas pu être vérifié auprès du serveur de licences de Mosaik (pas de connexion ?). Rien n'a été envoyé : réessayez dans un instant.", "Dieser Test konnte beim Lizenzserver von Mosaik nicht geprüft werden (keine Verbindung?). Nichts wurde gesendet: versuch es gleich noch einmal.", "No se pudo comprobar esta prueba con el servidor de licencias de Mosaik (¿sin conexión?). No se envió nada: inténtalo de nuevo en un momento.", "Questa prova non è stata verificata con il server delle licenze di Mosaik (nessuna connessione?). Non è stato inviato nulla: riprova tra un momento.", "Não foi possível verificar este teste no servidor de licenças da Mosaik (sem ligação?). Nada foi enviado: tente novamente daqui a pouco."]),
    ("No such webhook.", ["Aucun webhook avec cet id.", "Kein Webhook mit dieser ID.", "Ningún webhook con ese id.", "Nessun webhook con questo id.", "Nenhum webhook com esse id."]),
    ("Removed.",
     ["Supprimé.", "Entfernt.", "Eliminado.", "Rimosso.", "Removido."]),
    ("Connection links need MCP Pro or MCP Agent (7 days free): mosaik-mcp upgrade. On Free, connect accounts here with mosaik-mcp login.",
     ["Les liens de connexion demandent MCP Pro ou MCP Agent (7 jours gratuits) : mosaik-mcp upgrade. Avec Free, connectez les comptes ici avec mosaik-mcp login.", "Verbindungslinks brauchen MCP Pro oder MCP Agent (7 Tage gratis): mosaik-mcp upgrade. Mit Free verbindest du Konten hier mit mosaik-mcp login.", "Los enlaces de conexión necesitan MCP Pro o MCP Agent (7 días gratis): mosaik-mcp upgrade. Con Free, conecta las cuentas aquí con mosaik-mcp login.", "I link di collegamento richiedono MCP Pro o MCP Agent (7 giorni gratis): mosaik-mcp upgrade. Con Free, collega gli account qui con mosaik-mcp login.", "Os links de conexão precisam de MCP Pro ou MCP Agent (7 dias grátis): mosaik-mcp upgrade. No Free, conecte as contas aqui com mosaik-mcp login."]),
    ("--minutes: from 1 to {}.",
     ["--minutes : de 1 à {}.", "--minutes: von 1 bis {}.", "--minutes: de 1 a {}.", "--minutes: da 1 a {}.", "--minutes: de 1 a {}."]),
    ("Valid until {} (once), served by mosaik-mcp http. Revoke it: mosaik-mcp connect revoke {}",
     ["Valable jusqu'à {} (une fois), servi par mosaik-mcp http. Le révoquer : mosaik-mcp connect revoke {}", "Gültig bis {} (einmal), bereitgestellt von mosaik-mcp http. Widerrufen: mosaik-mcp connect revoke {}", "Válido hasta {} (una vez), servido por mosaik-mcp http. Revocarlo: mosaik-mcp connect revoke {}", "Valido fino a {} (una volta), servito da mosaik-mcp http. Revocarlo: mosaik-mcp connect revoke {}", "Válido até {} (uma vez), servido por mosaik-mcp http. Revogar: mosaik-mcp connect revoke {}"]),
    ("Log: {}",
     ["Journal : {}", "Protokoll: {}", "Registro: {}", "Log: {}", "Registro: {}"]),
    ("Check it: mosaik-mcp daemon status · remove it: mosaik-mcp daemon uninstall",
     ["Le vérifier : mosaik-mcp daemon status · le retirer : mosaik-mcp daemon uninstall", "Prüfen: mosaik-mcp daemon status · entfernen: mosaik-mcp daemon uninstall", "Comprobarlo: mosaik-mcp daemon status · quitarlo: mosaik-mcp daemon uninstall", "Verificarlo: mosaik-mcp daemon status · rimuoverlo: mosaik-mcp daemon uninstall", "Verificar: mosaik-mcp daemon status · remover: mosaik-mcp daemon uninstall"]),
    ("Background service: not installed (mosaik-mcp daemon install).",
     ["Service en arrière-plan : non installé (mosaik-mcp daemon install).", "Hintergrunddienst: nicht installiert (mosaik-mcp daemon install).", "Servicio en segundo plano: no instalado (mosaik-mcp daemon install).", "Servizio in background: non installato (mosaik-mcp daemon install).", "Serviço em segundo plano: não instalado (mosaik-mcp daemon install)."]),
    ("running",
     ["en marche", "läuft", "en marcha", "in esecuzione", "em execução"]),
    ("not running",
     ["arrêté", "läuft nicht", "detenido", "non in esecuzione", "parado"]),
    ("Background service: installed, {}.",
     ["Service en arrière-plan : installé, {}.", "Hintergrunddienst: installiert, {}.", "Servicio en segundo plano: instalado, {}.", "Servizio in background: installato, {}.", "Serviço em segundo plano: instalado, {}."]),
    ("  runs: {}",
     ["  lance : {}", "  startet: {}", "  ejecuta: {}", "  esegue: {}", "  executa: {}"]),
    ("  (another mosaik-mcp than this one: mosaik-mcp daemon install points it at this one)",
     ["  (un autre mosaik-mcp que celui-ci : mosaik-mcp daemon install le fait pointer vers celui-ci)", "  (ein anderer mosaik-mcp als dieser: mosaik-mcp daemon install stellt ihn auf diesen um)", "  (otro mosaik-mcp distinto de este: mosaik-mcp daemon install lo apunta a este)", "  (un mosaik-mcp diverso da questo: mosaik-mcp daemon install lo punta a questo)", "  (outro mosaik-mcp, não este: mosaik-mcp daemon install o aponta para este)"]),
    ("  log: {}",
     ["  journal : {}", "  Protokoll: {}", "  registro: {}", "  log: {}", "  registro: {}"]),
    ("The engine runs now in a mosaik-mcp ({}).",
     ["Le moteur tourne en ce moment dans un mosaik-mcp ({}).", "Die Engine läuft gerade in einem mosaik-mcp ({}).", "El motor funciona ahora en un mosaik-mcp ({}).", "Il motore è ora in esecuzione in un mosaik-mcp ({}).", "O motor está rodando agora em um mosaik-mcp ({})."]),
    ("No mosaik-mcp runs the engine on this data folder now.",
     ["Aucun mosaik-mcp ne fait tourner le moteur sur ce dossier de données en ce moment.", "Gerade betreibt kein mosaik-mcp die Engine auf diesem Datenordner.", "Ahora ningún mosaik-mcp ejecuta el motor en esta carpeta de datos.", "Al momento nessun mosaik-mcp esegue il motore su questa cartella di dati.", "Nenhum mosaik-mcp está rodando o motor nesta pasta de dados agora."]),
    ("Start mosaik-mcp with your computer, in the background? It keeps your accounts connected, and the remote MCP needs it.",
     ["Démarrer mosaik-mcp avec votre ordinateur, en arrière-plan ? Il garde vos comptes connectés, et le MCP à distance en a besoin.", "mosaik-mcp mit deinem Computer im Hintergrund starten? Er hält deine Konten verbunden, und das Remote-MCP braucht ihn.", "¿Iniciar mosaik-mcp con tu ordenador, en segundo plano? Mantiene tus cuentas conectadas, y el MCP remoto lo necesita.", "Avviare mosaik-mcp con il tuo computer, in background? Mantiene connessi i tuoi account, e l'MCP remoto ne ha bisogno.", "Iniciar o mosaik-mcp com o seu computador, em segundo plano? Ele mantém suas contas conectadas, e o MCP remoto precisa dele."]),
    ("Background service",
     ["Service en arrière-plan", "Hintergrunddienst", "Servicio en segundo plano", "Servizio in background", "Serviço em segundo plano"]),
    ("starts with the computer",
     ["démarre avec l'ordinateur", "startet mit dem Computer", "se inicia con el ordenador", "si avvia con il computer", "inicia com o computador"]),
    ("no (mosaik-mcp daemon install)",
     ["non (mosaik-mcp daemon install)", "nein (mosaik-mcp daemon install)", "no (mosaik-mcp daemon install)", "no (mosaik-mcp daemon install)", "não (mosaik-mcp daemon install)"]),
    ("installed, not running: {} (mosaik-mcp daemon status)",
     ["installé, arrêté : {} (mosaik-mcp daemon status)", "installiert, läuft nicht: {} (mosaik-mcp daemon status)", "instalado, detenido: {} (mosaik-mcp daemon status)", "installato, non in esecuzione: {} (mosaik-mcp daemon status)", "instalado, parado: {} (mosaik-mcp daemon status)"]),
    ("yes, running ({})",
     ["oui, en marche ({})", "ja, läuft ({})", "sí, en marcha ({})", "sì, in esecuzione ({})", "sim, em execução ({})"]),
    ("service program",
     ["programme du service", "Programm des Dienstes", "programa del servicio", "programma del servizio", "programa do serviço"]),
    ("{} (not this one: mosaik-mcp daemon install points it here)",
     ["{} (pas celui-ci : mosaik-mcp daemon install le fait pointer ici)", "{} (nicht dieser: mosaik-mcp daemon install stellt ihn hierher um)", "{} (no este: mosaik-mcp daemon install lo apunta aquí)", "{} (non questo: mosaik-mcp daemon install lo punta qui)", "{} (não este: mosaik-mcp daemon install o aponta para cá)"]),
    ("engine running in",
     ["moteur lancé dans", "Engine läuft in", "motor en ejecución en", "motore in esecuzione in", "motor rodando em"]),
    ("this command only",
     ["cette commande seulement", "nur diesem Befehl", "solo este comando", "solo questo comando", "só este comando"]),
    // remote.rs, main.rs remote: the remote MCP (CLI and the browser's consent pages)
    ("The remote MCP needs MCP Pro (7 days free): mosaik-mcp upgrade",
     ["Le MCP à distance demande MCP Pro (7 jours gratuits) : mosaik-mcp upgrade", "Das Remote-MCP braucht MCP Pro (7 Tage gratis): mosaik-mcp upgrade", "El MCP remoto necesita MCP Pro (7 días gratis): mosaik-mcp upgrade", "L'MCP remoto richiede MCP Pro (7 giorni gratis): mosaik-mcp upgrade", "O MCP remoto precisa do MCP Pro (7 dias grátis): mosaik-mcp upgrade"]),
    ("The tunnel's address must start with https://",
     ["L'adresse du tunnel doit commencer par https://", "Die Adresse des Tunnels muss mit https:// beginnen", "La dirección del túnel debe empezar por https://", "L'indirizzo del tunnel deve iniziare con https://", "O endereço do túnel deve começar com https://"]),
    ("This build has no relay: use your own tunnel (mosaik-mcp remote tunnel <https URL>) or give one with --relay.",
     ["Cette version n'a pas de relais : utilisez votre propre tunnel (mosaik-mcp remote tunnel <https URL>) ou indiquez-en un avec --relay.", "Diese Version hat kein Relay: Nutze deinen eigenen Tunnel (mosaik-mcp remote tunnel <https URL>) oder gib eins mit --relay an.", "Esta versión no tiene relé: usa tu propio túnel (mosaik-mcp remote tunnel <https URL>) o indica uno con --relay.", "Questa versione non ha un relay: usa il tuo tunnel (mosaik-mcp remote tunnel <https URL>) o indicane uno con --relay.", "Esta versão não tem relay: use seu próprio túnel (mosaik-mcp remote tunnel <https URL>) ou indique um com --relay."]),
    ("Through Mosaik's relay. Its TLS ends at Cloudflare: the relay sees your requests in clear in its memory while it passes them on, and keeps nothing. To avoid any relay: mosaik-mcp remote tunnel <your https address>.",
     ["Via le relais de Mosaik. Son TLS se termine chez Cloudflare : le relais voit vos requêtes en clair dans sa mémoire pendant qu'il les transmet, et n'en garde rien. Pour vous passer de tout relais : mosaik-mcp remote tunnel <votre adresse https>.", "Über das Relay von Mosaik. Sein TLS endet bei Cloudflare: Das Relay sieht deine Anfragen im Klartext in seinem Speicher, während es sie weiterreicht, und behält nichts. Ganz ohne Relay: mosaik-mcp remote tunnel <deine https-Adresse>.", "A través del relé de Mosaik. Su TLS termina en Cloudflare: el relé ve tus peticiones en claro en su memoria mientras las transmite, y no guarda nada. Para no usar ningún relé: mosaik-mcp remote tunnel <tu dirección https>.", "Tramite il relay di Mosaik. Il suo TLS termina presso Cloudflare: il relay vede le tue richieste in chiaro nella sua memoria mentre le inoltra, e non conserva nulla. Per evitare qualsiasi relay: mosaik-mcp remote tunnel <il tuo indirizzo https>.", "Pelo relay do Mosaik. O TLS dele termina na Cloudflare: o relay vê suas requisições em texto claro na memória enquanto as repassa, e não guarda nada. Para não usar nenhum relay: mosaik-mcp remote tunnel <seu endereço https>."]),
    ("Saved. The remote MCP runs in the mosaik-mcp that runs the engine: start one with mosaik-mcp daemon install (with your computer) or mosaik-mcp daemon.",
     ["Enregistré. Le MCP à distance tourne dans le mosaik-mcp qui fait tourner le moteur : lancez-en un avec mosaik-mcp daemon install (avec votre ordinateur) ou mosaik-mcp daemon.", "Gespeichert. Das Remote-MCP läuft in dem mosaik-mcp, der die Engine betreibt: Starte einen mit mosaik-mcp daemon install (mit deinem Computer) oder mosaik-mcp daemon.", "Guardado. El MCP remoto funciona en el mosaik-mcp que ejecuta el motor: inicia uno con mosaik-mcp daemon install (con tu ordenador) o mosaik-mcp daemon.", "Salvato. L'MCP remoto gira nel mosaik-mcp che esegue il motore: avviane uno con mosaik-mcp daemon install (con il tuo computer) o mosaik-mcp daemon.", "Salvo. O MCP remoto roda no mosaik-mcp que executa o motor: inicie um com mosaik-mcp daemon install (com o seu computador) ou mosaik-mcp daemon."]),
    ("Off: the remote address stops answering within a few seconds. The accesses you gave stay until you revoke them (mosaik-mcp remote revoke).",
     ["Désactivé : l'adresse distante cesse de répondre en quelques secondes. Les accès que vous avez donnés restent jusqu'à ce que vous les révoquiez (mosaik-mcp remote revoke).", "Aus: Die Remote-Adresse antwortet in wenigen Sekunden nicht mehr. Die erteilten Zugriffe bleiben, bis du sie widerrufst (mosaik-mcp remote revoke).", "Desactivado: la dirección remota deja de responder en unos segundos. Los accesos que diste siguen hasta que los revoques (mosaik-mcp remote revoke).", "Disattivato: l'indirizzo remoto smette di rispondere in pochi secondi. Gli accessi che hai concesso restano finché non li revochi (mosaik-mcp remote revoke).", "Desativado: o endereço remoto para de responder em poucos segundos. Os acessos que você deu continuam até você revogá-los (mosaik-mcp remote revoke)."]),
    ("The remote MCP isn't running here: mosaik-mcp remote status.",
     ["Le MCP à distance ne tourne pas ici : mosaik-mcp remote status.", "Das Remote-MCP läuft hier nicht: mosaik-mcp remote status.", "El MCP remoto no está funcionando aquí: mosaik-mcp remote status.", "L'MCP remoto non è in esecuzione qui: mosaik-mcp remote status.", "O MCP remoto não está rodando aqui: mosaik-mcp remote status."]),
    ("No request is waiting. Add the connector in your AI app: its page shows the code to type here.",
     ["Aucune demande n'attend. Ajoutez le connecteur dans votre appli d'IA : sa page affiche le code à taper ici.", "Keine Anfrage wartet. Füge den Connector in deiner KI-App hinzu: Seine Seite zeigt den Code, den du hier eingibst.", "No hay ninguna solicitud esperando. Añade el conector en tu app de IA: su página muestra el código que debes escribir aquí.", "Nessuna richiesta in attesa. Aggiungi il connettore nella tua app di IA: la sua pagina mostra il codice da digitare qui.", "Nenhuma solicitação aguardando. Adicione o conector no seu app de IA: a página dele mostra o código para digitar aqui."]),
    ("mosaik-mcp remote approve <code> to allow one.",
     ["mosaik-mcp remote approve <code> pour en autoriser une.", "mosaik-mcp remote approve <code>, um eine zu erlauben.", "mosaik-mcp remote approve <code> para permitir una.", "mosaik-mcp remote approve <code> per consentirne una.", "mosaik-mcp remote approve <code> para permitir uma."]),
    ("No request waits with this code (it lives 10 minutes): start again from your AI app.",
     ["Aucune demande n'attend avec ce code (il vit 10 minutes) : recommencez depuis votre appli d'IA.", "Keine Anfrage wartet mit diesem Code (er gilt 10 Minuten): Fang in deiner KI-App neu an.", "Ninguna solicitud espera con este código (dura 10 minutos): vuelve a empezar desde tu app de IA.", "Nessuna richiesta attende con questo codice (vale 10 minuti): ricomincia dalla tua app di IA.", "Nenhuma solicitação aguarda com este código (ele vale 10 minutos): comece de novo pelo seu app de IA."]),
    ("Allow it?",
     ["L'autoriser ?", "Erlauben?", "¿Permitirlo?", "Consentirlo?", "Permitir?"]),
    ("Refused: nothing was given.",
     ["Refusé : rien n'a été accordé.", "Abgelehnt: Es wurde nichts erteilt.", "Rechazado: no se concedió nada.", "Rifiutato: non è stato concesso nulla.", "Recusado: nada foi concedido."]),
    ("Allowed: the page in the browser goes on by itself. Revoke it any time: mosaik-mcp remote revoke <name>.",
     ["Autorisé : la page du navigateur continue d'elle-même. Révocable à tout moment : mosaik-mcp remote revoke <name>.", "Erlaubt: Die Seite im Browser geht von selbst weiter. Jederzeit widerrufbar: mosaik-mcp remote revoke <name>.", "Permitido: la página del navegador continúa por sí sola. Puedes revocarlo cuando quieras: mosaik-mcp remote revoke <name>.", "Consentito: la pagina nel browser prosegue da sola. Puoi revocarlo quando vuoi: mosaik-mcp remote revoke <name>.", "Permitido: a página no navegador continua sozinha. Revogue quando quiser: mosaik-mcp remote revoke <name>."]),
    ("Remote MCP: off (mosaik-mcp remote on, or remote tunnel <https URL>).",
     ["MCP à distance : désactivé (mosaik-mcp remote on, ou remote tunnel <https URL>).", "Remote-MCP: aus (mosaik-mcp remote on, oder remote tunnel <https URL>).", "MCP remoto: desactivado (mosaik-mcp remote on, o remote tunnel <https URL>).", "MCP remoto: disattivato (mosaik-mcp remote on, o remote tunnel <https URL>).", "MCP remoto: desativado (mosaik-mcp remote on, ou remote tunnel <https URL>)."]),
    ("Mosaik's relay",
     ["le relais de Mosaik", "das Relay von Mosaik", "el relé de Mosaik", "il relay di Mosaik", "o relay do Mosaik"]),
    ("  ChatGPT: Plugins → + → Add custom MCP server. Claude: Customize → Connectors → + Add → Add custom connector.",
     ["  ChatGPT : Plugins → + → Add custom MCP server. Claude : Customize → Connectors → + Add → Add custom connector.", "  ChatGPT: Plugins → + → Add custom MCP server. Claude: Customize → Connectors → + Add → Add custom connector.", "  ChatGPT: Plugins → + → Add custom MCP server. Claude: Customize → Connectors → + Add → Add custom connector.", "  ChatGPT: Plugins → + → Add custom MCP server. Claude: Customize → Connectors → + Add → Add custom connector.", "  ChatGPT: Plugins → + → Add custom MCP server. Claude: Customize → Connectors → + Add → Add custom connector."]),
    ("  Then type here the code its page shows: mosaik-mcp remote approve <code>.",
     ["  Puis tapez ici le code que sa page affiche : mosaik-mcp remote approve <code>.", "  Gib dann hier den Code ein, den seine Seite zeigt: mosaik-mcp remote approve <code>.", "  Luego escribe aquí el código que muestra su página: mosaik-mcp remote approve <code>.", "  Poi digita qui il codice mostrato dalla sua pagina: mosaik-mcp remote approve <code>.", "  Depois digite aqui o código que a página mostra: mosaik-mcp remote approve <code>."]),
    ("Point your tunnel at http://127.0.0.1:{} (for example: cloudflared tunnel --url http://127.0.0.1:{}).",
     ["Faites pointer votre tunnel vers http://127.0.0.1:{} (par exemple : cloudflared tunnel --url http://127.0.0.1:{}).", "Richte deinen Tunnel auf http://127.0.0.1:{} (zum Beispiel: cloudflared tunnel --url http://127.0.0.1:{}).", "Apunta tu túnel a http://127.0.0.1:{} (por ejemplo: cloudflared tunnel --url http://127.0.0.1:{}).", "Punta il tuo tunnel su http://127.0.0.1:{} (per esempio: cloudflared tunnel --url http://127.0.0.1:{}).", "Aponte seu túnel para http://127.0.0.1:{} (por exemplo: cloudflared tunnel --url http://127.0.0.1:{})."]),
    ("Revoked: {} access(es). That app must be connected again to use your accounts.",
     ["Révoqué : {} accès. Cette appli devra être reconnectée pour utiliser vos comptes.", "Widerrufen: {} Zugriff(e). Diese App muss neu verbunden werden, um deine Konten zu nutzen.", "Revocado: {} acceso(s). Esa app tendrá que volver a conectarse para usar tus cuentas.", "Revocato: {} accesso/i. Quell'app dovrà essere ricollegata per usare i tuoi account.", "Revogado: {} acesso(s). Esse app terá de ser conectado de novo para usar suas contas."]),
    ("{} asks for: {}",
     ["{} demande : {}", "{} möchte: {}", "{} pide: {}", "{} chiede: {}", "{} pede: {}"]),
    ("It will reach your accounts from: {}",
     ["Il accédera à vos comptes depuis : {}", "Es greift auf deine Konten zu von: {}", "Accederá a tus cuentas desde: {}", "Accederà ai tuoi account da: {}", "Ele vai acessar suas contas a partir de: {}"]),
    ("your tunnel ({})",
     ["votre tunnel ({})", "deinen Tunnel ({})", "tu túnel ({})", "il tuo tunnel ({})", "seu túnel ({})"]),
    ("Remote MCP: on, through {}, but no mosaik-mcp runs the engine now: mosaik-mcp daemon install (or mosaik-mcp daemon).",
     ["MCP à distance : activé, via {}, mais aucun mosaik-mcp ne fait tourner le moteur en ce moment : mosaik-mcp daemon install (ou mosaik-mcp daemon).", "Remote-MCP: an, über {}, aber gerade betreibt kein mosaik-mcp die Engine: mosaik-mcp daemon install (oder mosaik-mcp daemon).", "MCP remoto: activado, a través de {}, pero ahora ningún mosaik-mcp ejecuta el motor: mosaik-mcp daemon install (o mosaik-mcp daemon).", "MCP remoto: attivo, tramite {}, ma al momento nessun mosaik-mcp esegue il motore: mosaik-mcp daemon install (o mosaik-mcp daemon).", "MCP remoto: ativado, por {}, mas nenhum mosaik-mcp está rodando o motor agora: mosaik-mcp daemon install (ou mosaik-mcp daemon)."]),
    ("Remote MCP: on, through {}.",
     ["MCP à distance : activé, via {}.", "Remote-MCP: an, über {}.", "MCP remoto: activado, a través de {}.", "MCP remoto: attivo, tramite {}.", "MCP remoto: ativado, por {}."]),
    ("  Address to add in your AI app: {}",
     ["  Adresse à ajouter dans votre appli d'IA : {}", "  Adresse für deine KI-App: {}", "  Dirección para añadir en tu app de IA: {}", "  Indirizzo da aggiungere nella tua app di IA: {}", "  Endereço para adicionar no seu app de IA: {}"]),
    ("Remote MCP: on, through {}, not connected: {}",
     ["MCP à distance : activé, via {}, non connecté : {}", "Remote-MCP: an, über {}, nicht verbunden: {}", "MCP remoto: activado, a través de {}, no conectado: {}", "MCP remoto: attivo, tramite {}, non connesso: {}", "MCP remoto: ativado, por {}, não conectado: {}"]),
    ("This request can't go on",
     ["Cette demande ne peut pas continuer", "Diese Anfrage kann nicht weitergehen", "Esta solicitud no puede continuar", "Questa richiesta non può proseguire", "Esta solicitação não pode continuar"]),
    ("Start again from your AI app.",
     ["Recommencez depuis votre appli d'IA.", "Fang in deiner KI-App neu an.", "Vuelve a empezar desde tu app de IA.", "Ricomincia dalla tua app di IA.", "Comece de novo pelo seu app de IA."]),
    ("It will come back to:",
     ["Il reviendra à :", "Es kehrt zurück zu:", "Volverá a:", "Tornerà a:", "Ele voltará para:"]),
    ("What may it do?",
     ["Que peut-il faire ?", "Was darf es tun?", "¿Qué puede hacer?", "Cosa può fare?", "O que ele pode fazer?"]),
    ("Read and search only",
     ["Lire et chercher seulement", "Nur lesen und suchen", "Solo leer y buscar", "Solo leggere e cercare", "Só ler e pesquisar"]),
    ("Read and reply (messages, reactions, files, voice notes)",
     ["Lire et répondre (messages, réactions, fichiers, messages vocaux)", "Lesen und antworten (Nachrichten, Reaktionen, Dateien, Sprachnachrichten)", "Leer y responder (mensajes, reacciones, archivos, notas de voz)", "Leggere e rispondere (messaggi, reazioni, file, messaggi vocali)", "Ler e responder (mensagens, reações, arquivos, mensagens de voz)"]),
    ("Read, reply, manage chats and call", ["Lire, répondre, gérer les conversations et appeler", "Lesen, antworten, Chats verwalten und anrufen", "Leer, responder, gestionar chats y llamar", "Leggere, rispondere, gestire le chat e chiamare", "Ler, responder, gerenciar conversas e ligar"]),
    ("Everything your plan allows (automations, broadcasts, scripts)",
     ["Tout ce que votre offre permet (automatisations, diffusions, scripts)", "Alles, was dein Tarif erlaubt (Automationen, Broadcasts, Skripte)", "Todo lo que permite tu plan (automatizaciones, difusiones, scripts)", "Tutto ciò che il tuo piano consente (automazioni, broadcast, script)", "Tudo o que seu plano permite (automações, transmissões, scripts)"]),
    ("Only these networks (none ticked: all)",
     ["Seulement ces réseaux (aucun coché : tous)", "Nur diese Netzwerke (keins angehakt: alle)", "Solo estas redes (ninguna marcada: todas)", "Solo queste reti (nessuna selezionata: tutte)", "Só estas redes (nenhuma marcada: todas)"]),
    ("Nothing is granted on this page: you will confirm on your computer with a code.",
     ["Rien n'est accordé sur cette page : vous confirmerez sur votre ordinateur avec un code.", "Auf dieser Seite wird nichts erteilt: Du bestätigst auf deinem Computer mit einem Code.", "En esta página no se concede nada: lo confirmarás en tu ordenador con un código.", "In questa pagina non viene concesso nulla: confermerai sul tuo computer con un codice.", "Nada é concedido nesta página: você vai confirmar no seu computador com um código."]),
    ("Continue",
     ["Continuer", "Weiter", "Continuar", "Continua", "Continuar"]),
    ("Cancel",
     ["Annuler", "Abbrechen", "Cancelar", "Annulla", "Cancelar"]),
    ("In a terminal on the computer where mosaik-mcp runs, type:",
     ["Dans un terminal de l'ordinateur où tourne mosaik-mcp, tapez :", "Gib in einem Terminal auf dem Computer, auf dem mosaik-mcp läuft, ein:", "En un terminal del ordenador donde funciona mosaik-mcp, escribe:", "In un terminale del computer dove gira mosaik-mcp, digita:", "Em um terminal do computador onde o mosaik-mcp roda, digite:"]),
    ("This page goes on by itself once you approve. The code works for 10 minutes.",
     ["Cette page continue d'elle-même une fois que vous avez approuvé. Le code est valable 10 minutes.", "Diese Seite geht von selbst weiter, sobald du zustimmst. Der Code gilt 10 Minuten.", "Esta página continúa sola en cuanto lo apruebes. El código vale 10 minutos.", "Questa pagina prosegue da sola appena approvi. Il codice vale 10 minuti.", "Esta página continua sozinha assim que você aprovar. O código vale 10 minutos."]),
    ("You didn't start this? Close this page: nothing is granted without the code.",
     ["Ce n'est pas vous ? Fermez cette page : rien n'est accordé sans le code.", "Das warst nicht du? Schließ diese Seite: Ohne den Code wird nichts erteilt.", "¿No fuiste tú? Cierra esta página: sin el código no se concede nada.", "Non sei stato tu? Chiudi questa pagina: senza il codice non viene concesso nulla.", "Não foi você? Feche esta página: nada é concedido sem o código."]),
    ("Confirm on your computer",
     ["Confirmez sur votre ordinateur", "Bestätige auf deinem Computer", "Confírmalo en tu ordenador", "Conferma sul tuo computer", "Confirme no seu computador"]),
    ("Done: back to your AI app…",
     ["C'est fait : retour à votre appli d'IA…", "Fertig: zurück zu deiner KI-App…", "Listo: volviendo a tu app de IA…", "Fatto: torno alla tua app di IA…", "Pronto: voltando ao seu app de IA…"]),
    ("{} asks to use your messaging accounts through mosaik-mcp on your computer.",
     ["{} demande à utiliser vos comptes de messagerie via mosaik-mcp sur votre ordinateur.", "{} möchte deine Messaging-Konten über mosaik-mcp auf deinem Computer nutzen.", "{} pide usar tus cuentas de mensajería a través de mosaik-mcp en tu ordenador.", "{} chiede di usare i tuoi account di messaggistica tramite mosaik-mcp sul tuo computer.", "{} pede para usar suas contas de mensagens pelo mosaik-mcp no seu computador."]),
    ("Connect {} to your Mosaik",
     ["Connecter {} à votre Mosaik", "{} mit deinem Mosaik verbinden", "Conectar {} a tu Mosaik", "Collega {} al tuo Mosaik", "Conectar {} ao seu Mosaik"]),
    // main.rs remote approve: --yes limits
    ("--yes allows read or reply access only: for more, answer yes on the terminal (or narrow it with --read or --profile reply).", ["--yes n'autorise qu'un accès pour lire ou répondre : pour plus, répondez oui dans le terminal (ou réduisez-le avec --read ou --profile reply).", "--yes erlaubt nur Lesen oder Antworten: Für mehr antworte im Terminal mit Ja (oder schränke ihn mit --read oder --profile reply ein).", "--yes solo permite leer o responder: para más, responde sí en el terminal (o redúcelo con --read o --profile reply).", "--yes consente solo di leggere o rispondere: per altro, rispondi sì nel terminale (o restringilo con --read o --profile reply).", "--yes só permite ler ou responder: para mais, responda sim no terminal (ou reduza com --read ou --profile reply)."]),
    // Audit lot F (21 Dec. 2026)
    ("{} (the previous entry was put back)",
     ["{} (l'entrée précédente a été remise)", "{} (der vorherige Eintrag wurde wiederhergestellt)", "{} (se restauró la entrada anterior)", "{} (la voce precedente è stata ripristinata)", "{} (a entrada anterior foi reposta)"]),
    ("{} (the previous entry couldn't be put back: Mosaik is there as \"mosaik-new\")",
     ["{} (l'entrée précédente n'a pas pu être remise : Mosaik y est sous « mosaik-new »)", "{} (der vorherige Eintrag konnte nicht wiederhergestellt werden: Mosaik steht dort als „mosaik-new“)", "{} (no se pudo restaurar la entrada anterior: Mosaik está como «mosaik-new»)", "{} (non è stato possibile ripristinare la voce precedente: Mosaik è presente come «mosaik-new»)", "{} (não foi possível repor a entrada anterior: o Mosaik está como «mosaik-new»)"]),
    ("account {}", ["compte {}", "Konto {}", "cuenta {}", "account {}", "conta {}"]),
    ("group", ["groupe", "Gruppe", "grupo", "gruppo", "grupo"]),
    ("private chat", ["conversation privée", "Einzelchat", "chat privado", "chat privata", "conversa privada"]),
    ("Kept as they were (settings of your own): {}",
     ["Laissés tels quels (réglages personnels) : {}", "Unverändert gelassen (eigene Einstellungen): {}", "Sin cambios (ajustes propios): {}", "Lasciati come erano (impostazioni personali): {}", "Mantidos como estavam (definições próprias): {}"]),
];

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{BTreeSet, HashMap};

    fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let m: HashMap<String, String> = pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        move |k| m.get(k).cloned()
    }

    #[test]
    fn the_language_from_the_environment() {
        assert_eq!(from_env(&env(&[])), None);
        assert_eq!(from_env(&env(&[("LANG", "fr_FR.UTF-8")])), Some(Lang::Fr));
        assert_eq!(from_env(&env(&[("LANG", "de_CH.UTF-8")])), Some(Lang::De));
        assert_eq!(from_env(&env(&[("LANG", "pt_BR.UTF-8")])), Some(Lang::Pt));
        assert_eq!(from_env(&env(&[("LANG", "ja_JP.UTF-8")])), Some(Lang::En), "another language: English");
        assert_eq!(from_env(&env(&[("LANG", "C.UTF-8")])), Some(Lang::En));
        // LC_ALL over LC_MESSAGES over LANG.
        assert_eq!(from_env(&env(&[("LANG", "fr_FR.UTF-8"), ("LC_MESSAGES", "es_ES.UTF-8")])), Some(Lang::Es));
        assert_eq!(from_env(&env(&[("LANG", "fr_FR.UTF-8"), ("LC_MESSAGES", "es_ES.UTF-8"), ("LC_ALL", "it_IT.UTF-8")])), Some(Lang::It));
        // LANGUAGE's list: its first language we have; not with the C locale.
        assert_eq!(from_env(&env(&[("LANG", "en_US.UTF-8"), ("LANGUAGE", "ja:de:fr")])), Some(Lang::De));
        assert_eq!(from_env(&env(&[("LC_ALL", "C"), ("LANGUAGE", "fr")])), Some(Lang::En));
        assert_eq!(from_env(&env(&[("LANG", "C.UTF-8"), ("LANGUAGE", "fr_FR:en")])), Some(Lang::Fr));
        // MOSAIK_MCP_LANG chooses, over everything.
        assert_eq!(from_env(&env(&[("LC_ALL", "fr_FR.UTF-8"), ("MOSAIK_MCP_LANG", "en")])), Some(Lang::En));
        assert_eq!(from_env(&env(&[("MOSAIK_MCP_LANG", "it")])), Some(Lang::It));
        assert_eq!(from_env(&env(&[("LANG", "   ")])), None);
    }

    #[test]
    fn words_in_each_language() {
        assert_eq!(tr(Lang::En, "Nothing was stopped."), "Nothing was stopped.");
        assert_eq!(tr(Lang::Fr, "Nothing was stopped."), "Rien n'était arrêté.");
        assert_eq!(trf(Lang::De, "Unknown network {}: {}.", &["x", "whatsapp"]), "Unbekanntes Netzwerk x: whatsapp.");
        assert_eq!(tr(Lang::Es, "not in the table"), "not in the table");
        assert!(tr(Lang::Pt, HELP[0]).starts_with("mosaik-mcp: seu WhatsApp"));
        assert_eq!(money(Lang::En, 1250, "eur"), "12.50 €");
        assert_eq!(money(Lang::Fr, 1250, "eur"), "12,50 €");
        assert_eq!(money(Lang::De, 2500, "eur"), "25 €");
        assert_eq!(money(Lang::En, 599, "usd"), "$5.99");
        assert_eq!(date(Lang::Fr, 2027, 1, 31), "31 janvier 2027");
        assert_eq!(date(Lang::Fr, 2027, 1, 1), "1er janvier 2027");
        assert_eq!(date(Lang::De, 2027, 1, 31), "31. Januar 2027");
        assert_eq!(date(Lang::Es, 2027, 1, 31), "31 de enero de 2027");
        assert_eq!(date(Lang::It, 2027, 1, 31), "31 gennaio 2027");
        assert_eq!(date(Lang::Pt, 2027, 1, 31), "31 de janeiro de 2027");
        assert_eq!(per(Lang::Fr, "month", 1), "/mois");
        assert_eq!(per(Lang::En, "month", 3), " every 3 months");
        assert_eq!(per(Lang::De, "year", 2), " alle 2 Jahre");
        for a in ["y", "Yes", "oui", "ja", "sí", "sim", "s"] {
            assert!(is_yes(a), "{a}");
        }
        for a in ["n", "non", "nein", "no", "não", "", "stop", "skip", "jamais", "sans"] {
            assert!(!is_yes(a), "{a}");
        }
    }

    /// Every translation keeps the English text's `{}`, its numbers and its commands, so that no
    /// language says another price, limit or command.
    #[test]
    fn translations_keep_the_numbers() {
        let digits = |s: &str| -> Vec<String> {
            let mut out = vec![];
            let mut cur = String::new();
            for c in s.chars() {
                if c.is_ascii_digit() {
                    cur.push(c);
                } else if !cur.is_empty() && !(matches!(c, '.' | ',') ) {
                    out.push(std::mem::take(&mut cur));
                } else if !cur.is_empty() {
                    // "12.50" and "12,50" are the same number.
                    cur.push('.');
                }
            }
            if !cur.is_empty() {
                out.push(cur);
            }
            let mut out: Vec<String> = out.into_iter().map(|n| n.trim_end_matches('.').to_string()).collect();
            out.sort();
            out
        };
        // The flags, and the word after each "mosaik-mcp" (its command).
        let commands = |s: &str| -> BTreeSet<String> {
            let words: Vec<&str> = s.split_whitespace().map(|w| w.trim_matches(|c: char| !c.is_alphanumeric() && c != '-')).collect();
            let mut out: BTreeSet<String> = words.iter().filter(|w| w.starts_with("--")).map(|w| w.to_string()).collect();
            const COMMANDS: [&str; 23] = ["remote", "login", "status", "chats", "call", "script", "tool", "explore", "daemon", "setup", "doctor", "upgrade", "account", "plan", "manage", "activate", "panic", "resume", "limits", "token", "http", "whisper", "skill"];
            out.extend(words.windows(2).filter(|p| p[0] == "mosaik-mcp" && COMMANDS.contains(&p[1])).map(|p| p[1].to_string()));
            out
        };
        let mut seen = BTreeSet::new();
        for (en, tr) in TABLE.iter().copied().chain(std::iter::once((HELP[0], [HELP[1], HELP[2], HELP[3], HELP[4], HELP[5]]))) {
            assert!(seen.insert(en), "twice in the table: {en}");
            for (i, t) in tr.iter().enumerate() {
                let l = Lang::ALL[i + 1].code();
                assert!(!t.is_empty(), "{l}: empty for {en}");
                assert_eq!(en.matches("{}").count(), t.matches("{}").count(), "{l}: not the same {{}} in {t:?} for {en:?}");
                assert_eq!(digits(en), digits(t), "{l}: not the same numbers in {t:?} for {en:?}");
                assert_eq!(commands(en), commands(t), "{l}: not the same commands in {t:?} for {en:?}");
                assert_eq!(en.matches('\n').count(), t.matches('\n').count(), "{l}: not the same lines in {t:?}");
            }
        }
    }

    /// Every text the code asks for (`i18n::t("…")`, `tf`, `tr`, `trf`) is in the table.
    #[test]
    fn every_text_is_in_the_table() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut missing = vec![];
        let mut found = 0;
        for f in std::fs::read_dir(&dir).unwrap() {
            let p = f.unwrap().path();
            if p.file_name().is_some_and(|n| n == "i18n.rs") {
                continue;
            }
            let src = std::fs::read_to_string(&p).unwrap();
            for start in ["i18n::t(\"", "i18n::tf(\""].iter().flat_map(|pat| src.match_indices(pat).map(move |(i, _)| i + pat.len())).chain(["i18n::tr(l, \"", "i18n::trf(l, \""].iter().flat_map(|pat| src.match_indices(pat).map(move |(i, _)| i + pat.len()))) {
                // The literal up to its closing quote, unescaped.
                let mut s = String::new();
                let mut it = src[start..].chars();
                while let Some(c) = it.next() {
                    match c {
                        '"' => break,
                        '\\' => match it.next() {
                            Some('n') => s.push('\n'),
                            Some(c) => s.push(c),
                            None => break,
                        },
                        c => s.push(c),
                    }
                }
                found += 1;
                if !TABLE.iter().any(|(k, _)| *k == s) {
                    missing.push(format!("{}: {s:?}", p.display()));
                }
            }
        }
        assert!(found > 100, "only {found} texts found: is the code calling i18n::t?");
        assert!(missing.is_empty(), "not in the table:\n{}", missing.join("\n"));
    }
}
