//! "My subscription": what the user's plan is now, as the licence server reads it from Stripe
//! (state, trial, renewal, cancellation, price, an offer running, email, devices), the licence key
//! to paste in the Mosaik app (Mosaik App Premium is included), and a link to Stripe's page to
//! manage it (card, cancel, invoices).
//!
//! The key is shown only to the user on this computer (the CLI, stdio, or an HTTP token of full
//! scope): server.rs decides, and the audit log never has it (it keeps a call's arguments, and
//! this tool's arguments have no key).

use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::core::Core;
use crate::i18n::{self, Lang};

/// Where the key goes in the app, in the menus' own words in each language (android
/// PremiumScreen.kt and I18n*.kt, desktop Settings.svelte and i18n). English for the AI, which
/// answers in the user's language; the terminal's language for `mosaik-mcp account`.
pub fn where_to_paste(l: Lang) -> &'static str {
    match l {
        Lang::En => "Mosaik App Premium is included: paste this key into the Mosaik app. \
Android: Settings → Mosaik Plus & Premium → I have a licence key → Unlock. \
Computer: Settings → Premium → \"Licence key or beta code\" → Activate. \
One key works on 3 devices in total, including this computer.",
        Lang::Fr => "Mosaik App Premium est inclus : collez cette clé dans l'appli Mosaik. \
Android : Réglages → Mosaik Plus et Premium → J’ai une clé de licence → Débloquer. \
Ordinateur : Réglages → Premium → « Clé de licence ou code bêta » → Activer. \
Une clé fonctionne sur 3 appareils en tout, cet ordinateur compris.",
        Lang::De => "Mosaik App Premium ist inklusive: Füge diesen Schlüssel in die Mosaik-App ein. \
Android: Einstellungen → Mosaik Plus & Premium → Ich habe einen Lizenzschlüssel → Entsperren. \
Computer: Einstellungen → Premium → „Lizenzschlüssel oder Beta-Code“ → Aktivieren. \
Ein Schlüssel gilt für insgesamt 3 Geräte, dieser Computer eingeschlossen.",
        Lang::Es => "Mosaik App Premium está incluido: pega esta clave en la app Mosaik. \
Android: Ajustes → Mosaik Plus y Premium → Tengo una clave de licencia → Desbloquear. \
Ordenador: Ajustes → Premium → «Clave de licencia o código beta» → Activar. \
Una clave sirve para 3 dispositivos en total, incluido este ordenador.",
        Lang::It => "Mosaik App Premium è incluso: incolla questa chiave nell'app Mosaik. \
Android: Impostazioni → Mosaik Plus e Premium → Ho una chiave di licenza → Sblocca. \
Computer: Impostazioni → Premium → «Chiave di licenza o codice beta» → Attiva. \
Una chiave vale per 3 dispositivi in tutto, questo computer compreso.",
        Lang::Pt => "O Mosaik App Premium está incluído: cole esta chave no app Mosaik. \
Android: Configurações → Mosaik Plus e Premium → Tenho uma chave de licença → Desbloquear. \
Computador: Configurações → Premium → \"Chave de licença ou código beta\" → Ativar. \
Uma chave vale para 3 dispositivos no total, incluindo este computador.",
    }
}

/// A price in its money: "12.50 €", "25 €", "$5.99" (English).
#[cfg(test)]
fn money(cents: i64, currency: &str) -> String {
    i18n::money(Lang::En, cents, currency)
}

/// "31 January 2027", from seconds since 1970 (English).
#[cfg(test)]
fn day(secs: i64) -> String {
    day_in(secs, Lang::En)
}

/// The day in words in language `l`.
pub fn day_in(secs: i64, l: Lang) -> String {
    let t = crate::text::time(secs * 1000);
    let d = t.split(' ').next().unwrap_or("");
    let mut p = d.split('-');
    let (Some(y), Some(m), Some(dd)) = (p.next(), p.next(), p.next()) else { return d.to_string() };
    match (y.parse(), m.parse(), dd.parse()) {
        (Ok(y), Ok(m), Ok(dd)) => i18n::date(l, y, m, dd),
        _ => d.to_string(),
    }
}

/// The offer running on mosaik-mcp's plans, as /plans shows it (`plans`: its answer), in words:
/// "Launch offer (MCP Agent): 12.50 €/month for the first 3 months, then 25 €/month, until 31
/// January 2027". None when there is none.
pub fn offer_line(plans: &Value) -> Option<String> {
    offer_line_in(plans, Lang::En)
}

/// The offer in language `l`.
pub fn offer_line_in(plans: &Value, l: Lang) -> Option<String> {
    let p = plans["plans"].as_array()?.iter().find(|p| p["promo"].is_object())?;
    let o = &p["promo"];
    let cur = p["currency"].as_str().unwrap_or("eur");
    let (first, full) = (o["firstAmount"].as_i64()?, p["amount"].as_i64()?);
    let months = o["months"].as_i64().unwrap_or(1);
    let tier = if p["tier"] == "agent" { "MCP Agent" } else { "MCP Pro" };
    // The licence server's own title in this language (MCP_PROMO's "title"), else ours.
    let title = o["title"][l.code()].as_str().map(str::to_string).unwrap_or_else(|| i18n::tr(l, if o["name"] == "launch" { "Launch offer" } else { "Offer" }).to_string());
    let when = if months > 1 { i18n::trf(l, "for the first {} months", &[&months.to_string()]) } else { i18n::tr(l, "for the first month").to_string() };
    // "until" is the end (exclusive) of its last day.
    let last = o["until"].as_i64().map(|u| day_in(u - 1, l)).unwrap_or_default();
    // The free days only when this computer can still have them (once per buyer).
    let trial = match p["trialDays"].as_i64() {
        Some(d) if d > 0 => i18n::trf(l, " ({} days free first)", &[&d.to_string()]),
        _ => String::new(),
    };
    Some(i18n::trf(l, "{} ({}): {}/month {}, then {}/month{}, until {}", &[&title, tier, &i18n::money(l, first, cur), &when, &i18n::money(l, full, cur), &trial, &last]))
}

/// The offer last read: when, its words, and when it ends (unix seconds).
static OFFER: Mutex<Option<(Instant, Option<String>, Option<i64>)>> = Mutex::new(None);

/// When the offer of /plans' answer ends (unix seconds), if it says.
fn offer_until(plans: &Value) -> Option<i64> {
    plans["plans"].as_array()?.iter().find(|p| p["promo"].is_object())?["promo"]["until"].as_i64()
}

/// A cached offer, if it can still be said: read less than an hour ago (ten minutes after a
/// failed look), and not over since (`now`: unix seconds).
fn cached(c: &(Instant, Option<String>, Option<i64>), now: i64) -> Option<Option<String>> {
    let (at, o, until) = c;
    let keep = if o.is_some() { 3600 } else { 600 };
    if at.elapsed() >= Duration::from_secs(keep) {
        return None;
    }
    Some(o.clone().filter(|_| until.is_none_or(|u| u > now)))
}

fn now_secs() -> i64 {
    crate::text::now_ms() / 1000
}

/// The offer running now (cached an hour; ten minutes after a failed look).
pub fn offer(core: &Core) -> Option<String> {
    if let Some(o) = OFFER.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|c| cached(c, now_secs())) {
        return o;
    }
    let v = crate::billing::plans(core).ok();
    let o = v.as_ref().and_then(offer_line);
    let until = v.as_ref().and_then(offer_until);
    *OFFER.lock().unwrap_or_else(|e| e.into_inner()) = Some((Instant::now(), o.clone(), until));
    o.filter(|_| until.is_none_or(|u| u > now_secs()))
}

/// The offer, if one was already read (no network): for the refusals' text. Never one read too
/// long ago, or one that has ended since.
pub fn offer_known() -> Option<String> {
    OFFER.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|c| cached(c, now_secs())).flatten()
}

/// The subscription in words, from /account's answer `a` at `now` (seconds), in language `l`.
pub fn describe(a: &Value, now: i64, l: Lang) -> Value {
    let s = |k: &str| a[k].as_str().unwrap_or("").to_string();
    let n = |k: &str| a[k].as_i64();
    let cur = s("currency");
    let money = |c: i64| i18n::money(l, c, &cur);
    let day = |t: i64| day_in(t, l);
    let price = n("amount").map(|c| format!("{}{}", money(c), i18n::per(l, &s("interval"), n("interval_count").unwrap_or(1))));
    // An offer still running at a date: its price then.
    let offer_at = |t: i64| -> Option<i64> {
        let d = &a["discount"];
        let amount = n("amount")?;
        if !d.is_object() || d["until"].as_i64().is_some_and(|u| u <= t) {
            return None;
        }
        let pct = d["percent"].as_f64().unwrap_or(0.0);
        let off = d["amount_off"].as_i64().unwrap_or(0);
        Some(if pct > 0.0 { (amount as f64 * (100.0 - pct) / 100.0).round() as i64 } else { (amount - off).max(0) })
    };
    let cancel = a["cancel_at_period_end"] == true || n("cancel_at").is_some_and(|c| c > now);
    let ends = n("cancel_at").or(n("period_end"));
    let mut out = json!({});
    let (status, next) = match s("status").as_str() {
        "revoked" => (i18n::tr(l, "ended: refunded or disputed").to_string(), None),
        "trialing" if cancel => (i18n::trf(l, "free trial until {}, cancelled: nothing will be charged, it ends then", &[&n("trial_end").map(day).unwrap_or_default()]), None),
        "trialing" => (i18n::trf(l, "free trial until {}", &[&n("trial_end").map(day).unwrap_or_default()]), n("trial_end").or(n("period_end"))),
        // Cancelled, but a payment failed before: what is owed is still owed.
        "past_due" if cancel => (i18n::trf(l, "payment failed and cancelled: ends on {}; the amount already due is still owed (update the card on the Stripe page: mosaik-mcp manage)", &[&ends.map(day).unwrap_or_default()]), None),
        "active" if cancel => (i18n::trf(l, "active, cancelled: ends on {} (nothing more will be charged)", &[&ends.map(day).unwrap_or_default()]), None),
        "active" if a["subscription"] == false => (i18n::tr(l, "active").to_string(), None),
        "active" => (i18n::trf(l, "active, renews on {}", &[&n("period_end").map(day).unwrap_or_default()]), n("period_end")),
        // Not a payment to come: the one that failed, still owed.
        "past_due" => (i18n::tr(l, "payment failed: Stripe will try the card again; update it on the Stripe page (mosaik-mcp manage)").to_string(), None),
        "canceled" | "unpaid" | "incomplete_expired" | "ended" => (n("ended_at").map_or_else(|| i18n::tr(l, "ended").to_string(), |e| i18n::trf(l, "ended on {}", &[&day(e)])), None),
        "incomplete" => (i18n::tr(l, "waiting for the first payment").to_string(), None),
        other => (other.to_string(), None),
    };
    out["status"] = json!(status);
    if let Some(t) = n("trial_code_until") {
        out["status"] = json!(i18n::trf(l, "trial (beta code) until {}", &[&day(t)]));
    }
    if let Some(p) = &price {
        out["price"] = json!(p);
    }
    if let (Some(t), Some(amount)) = (next, n("amount")) {
        let pay = offer_at(t).unwrap_or(amount);
        // Worked out from the price and the offer: Stripe's invoice may differ (tax, credit, a change of plan).
        out["next_payment"] = json!(i18n::trf(l, "about {} on {}", &[&money(pay), &day(t)]));
    }
    if a["discount"].is_object() && a["discount"]["until"].as_i64().is_none_or(|u| u > now) {
        let d = &a["discount"];
        let what = if d["percent"].as_f64().unwrap_or(0.0) > 0.0 { format!("-{} %", d["percent"]) } else { format!("-{}", money(d["amount_off"].as_i64().unwrap_or(0))) };
        out["offer"] = json!(format!("{what}{}", d["until"].as_i64().map(|u| i18n::trf(l, " until {}", &[&day(u)])).unwrap_or_default()));
    }
    if let Some(e) = a["email"].as_str() {
        out["email"] = json!(e);
    }
    if a["devices"].is_object() {
        out["devices"] = json!(i18n::trf(l, "{} of {}", &[&a["devices"]["used"].to_string(), &a["devices"]["max"].to_string()]));
    }
    out
}

/// The plan's names from the server's tiers (or this install's).
fn names(mcp: &str, app: &str, l: Lang) -> (String, String) {
    let mcp = omnicore::McpTier::parse(mcp).name().to_string();
    let app = match app {
        "premium" => i18n::tr(l, "Mosaik App Premium (included)"),
        "privacy" => "Mosaik App Extra Privacy",
        "plus" => "Mosaik App Plus",
        _ => i18n::tr(l, "none"),
    };
    (mcp, app.to_string())
}

/// What a licence server error means for the user.
fn error_note(e: &str, l: Lang) -> (&'static str, String) {
    let low = e.to_lowercase();
    if low.contains("too many") {
        ("busy", i18n::tr(l, "Too many requests from this connection today: try again tomorrow.").into())
    } else if low.contains("unknown licence") {
        ("unknown", i18n::tr(l, "The licence server doesn't know this key (removed, refunded or mistyped). `mosaik-mcp account` shows the key on the computer that bought the plan: mosaik-mcp activate <key>. Or a new plan: mosaik-mcp upgrade.").into())
    } else if low.contains("not on this licence") {
        ("replaced", i18n::tr(l, "This computer isn't on the licence (never activated here, or another device took its place; 3 at most): mosaik-mcp activate <key> adds it.").into())
    } else if low.contains("unreachable") || low.contains("connect") || low.contains("timed out") || low.contains("dns") {
        ("offline", i18n::tr(l, "The licence server can't be reached right now (offline?): here is what this computer knows. Try again once you're connected.").into())
    } else {
        ("error", i18n::trf(l, "The licence server answered: {}", &[e]))
    }
}

/// "My subscription" for this install. `show_key`: the licence key and the link to Stripe's page
/// may be shown (the user on this computer). `portal`: also open a link to Stripe's page. `l`:
/// the language of the sentences (English for the AI; the CLI asks for the terminal's).
pub fn account(core: &Core, show_key: bool, portal: bool, l: Lang) -> Value {
    let st: Value = core.engine.premium_status().ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(Value::Null);
    let key = st["key"].as_str().unwrap_or("").to_string();
    let tier = core.engine.mcp_tier();
    if key.is_empty() {
        let mut out = json!({
            "mcp_plan": tier.name(),
            "status": i18n::tr(l, "no paid plan on this computer"),
            "discovery_pack": crate::plans::credits_json(&core.engine.mcp_credits()),
            "upgrade": i18n::tr(l, "mosaik-mcp upgrade (MCP Pro or MCP Agent, 7 days free), or the plan tool with action buy"),
            "already_paid": i18n::tr(l, "Paid on another computer or in the app? mosaik-mcp activate <licence key> (`mosaik-mcp account` shows it on the computer that bought the plan)."),
        });
        let o = if l == Lang::En { offer(core) } else { crate::billing::plans(core).ok().and_then(|v| offer_line_in(&v, l)) };
        if let Some(o) = o {
            out["offer"] = json!(o);
        }
        return out;
    }
    let mut out = match core.engine.premium_request("/account".into(), "{}".into()) {
        Ok(s) => {
            let a: Value = serde_json::from_str(&s).unwrap_or(Value::Null);
            // Another plan than this computer's token (changed on Stripe's page): the token is
            // renewed now, so what the account says is also what works.
            if a["mcp_tier"].as_str().is_some_and(|t| t != st["mcp_tier"].as_str().unwrap_or("")) || (a["plan"].is_string() && a["plan"] != st["plan"]) {
                let _ = core.engine.premium_renew_now();
            }
            let (mcp, app) = names(a["mcp_tier"].as_str().unwrap_or(""), a["app_tier"].as_str().unwrap_or(""), l);
            let mut out = json!({ "mcp_plan": mcp, "app_plan": app, "plan_id": a["plan"] });
            if let (Value::Object(o), Value::Object(d)) = (&mut out, describe(&a, crate::text::now_ms() / 1000, l)) {
                o.extend(d);
            }
            if a["live"] == false {
                out["note"] = json!(i18n::tr(l, "The licence server couldn't reach Stripe just now: this is the state it last saw."));
            }
            if portal && show_key && a["manage"] == true {
                match manage_link(core, l) {
                    Ok(u) => out["manage_url"] = json!(u),
                    Err(e) => out["manage_url_error"] = json!(e),
                }
            } else if a["manage"] == true {
                out["manage"] = json!(i18n::tr(l, "the Stripe page (card, cancellation, invoices): mosaik-mcp manage, or the plan tool with action manage"));
            }
            out
        }
        Err(e) => {
            let (kind, note) = error_note(&e.to_string(), l);
            let expires = st["expires"].as_i64().unwrap_or(0);
            let (mcp, app) = names(st["mcp_tier"].as_str().unwrap_or(""), st["tier"].as_str().unwrap_or(""), l);
            let mut out = json!({ "mcp_plan": mcp, "app_plan": app, "plan_id": st["plan"], "state": kind, "note": note });
            if st["active"] == true && expires > 0 {
                out["status"] = json!(i18n::trf(l, "works on this computer until {} without the server (renewed whenever it is online)", &[&day_in(expires, l)]));
            } else if let Some(r) = st["reason"].as_str().filter(|r| !r.is_empty()) {
                out["status"] = json!(i18n::trf(l, "not active here: {}", &[r]));
            }
            out
        }
    };
    if show_key {
        out["licence_key"] = json!(key);
        out["use_the_key"] = json!(where_to_paste(l));
    } else {
        out["licence_key"] = json!("hidden: the user sees it with `mosaik-mcp account` in a terminal on this computer");
    }
    out
}

/// A link to Stripe's page for this install's subscription (card, cancel, invoices).
pub fn manage_link(core: &Core, l: Lang) -> Result<String, String> {
    let s = core.engine.premium_request("/portal".into(), json!({ "from": "mcp" }).to_string()).map_err(|e| {
        let e = e.to_string();
        if e.contains("no licence key") { i18n::tr(l, "No paid plan on this computer: nothing to manage (mosaik-mcp upgrade).").to_string() } else { error_note(&e, l).1 }
    })?;
    let v: Value = serde_json::from_str(&s).map_err(|e| e.to_string())?;
    v["url"].as_str().filter(|u| u.starts_with("https://")).map(str::to_string).ok_or_else(|| "Stripe's page came without its address".into())
}

/// The account as lines for the terminal, the labels in language `l`.
pub fn lines(v: &Value, l: Lang) -> Vec<String> {
    const ROWS: [(&str, &str); 15] = [
        ("MCP plan", "mcp_plan"),
        ("App plan", "app_plan"),
        ("Status", "status"),
        ("Price", "price"),
        ("Offer", "offer"),
        ("Next payment", "next_payment"),
        ("Account email", "email"),
        ("Devices", "devices"),
        ("Licence key", "licence_key"),
        ("", "use_the_key"),
        ("Manage", "manage_url"),
        ("Manage", "manage_url_error"),
        ("Note", "note"),
        ("Upgrade", "upgrade"),
        ("", "already_paid"),
    ];
    let label = |en: &'static str| if en.is_empty() { "" } else if en == "Offer" { i18n::tr(l, "Offer:").trim_end_matches(':').trim_end() } else { i18n::tr(l, en) };
    let shown: Vec<_> = ROWS.iter().filter_map(|(en, k)| v[*k].as_str().filter(|t| !t.is_empty()).map(|t| (label(en), *k, t))).collect();
    let width = shown.iter().map(|(lb, ..)| lb.chars().count()).max().unwrap_or(0).max(14);
    shown
        .into_iter()
        .map(|(lb, k, t)| {
            let pad = " ".repeat(width - lb.chars().count());
            if k == "licence_key" { format!("  {lb}{pad} \x1b[1m{t}\x1b[0m") } else { format!("  {lb}{pad} {t}") }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_798_000_000; // 2026-12-23

    #[test]
    fn money_and_days() {
        assert_eq!(money(1250, "eur"), "12.50 €");
        assert_eq!(money(2500, "chf"), "CHF 25");
        assert_eq!(money(599, "usd"), "$5.99");
        assert_eq!(day(1_801_440_000 - 1), "31 January 2027");
    }

    /// The launch offer in words, only when /plans has one.
    #[test]
    fn the_offer_in_words() {
        let plans = json!({ "plans": [
            { "id": "mcp_pro_monthly", "tier": "pro", "amount": 1200, "currency": "eur" },
            { "id": "mcp_agent_monthly", "tier": "agent", "amount": 2500, "currency": "eur", "trialDays": 7,
              "promo": { "name": "launch", "percent": 50, "firstAmount": 1250, "months": 3, "until": 1_801_440_000, "title": { "en": "Launch offer" } } },
        ] });
        assert_eq!(offer_line(&plans).unwrap(), "Launch offer (MCP Agent): 12.50 €/month for the first 3 months, then 25 €/month (7 days free first), until 31 January 2027");
        // A buyer who already had the free days isn't promised them again.
        let mut again = plans.clone();
        again["plans"][1]["trialDays"] = json!(0);
        assert_eq!(offer_line(&again).unwrap(), "Launch offer (MCP Agent): 12.50 €/month for the first 3 months, then 25 €/month, until 31 January 2027");
        let none = json!({ "plans": [{ "id": "mcp_agent_monthly", "tier": "agent", "amount": 2500, "currency": "eur" }] });
        assert_eq!(offer_line(&none), None);
    }

    /// A trial with the offer, cancellation not asked: the first payment at the offer's price.
    #[test]
    fn trial_with_the_offer() {
        let a = json!({ "plan": "mcp_agent_monthly", "status": "trialing", "subscription": true, "trial_end": NOW + 5 * 86400, "period_end": NOW + 5 * 86400,
            "amount": 2500, "currency": "eur", "interval": "month", "interval_count": 1, "email": "a@example.org", "devices": { "used": 1, "max": 3 },
            "discount": { "percent": 50, "amount_off": 0, "until": NOW + 80 * 86400 } });
        let d = describe(&a, NOW, Lang::En);
        assert!(d["status"].as_str().unwrap().starts_with("free trial until 28 December 2026"), "{d}");
        assert_eq!(d["price"], "25 €/month");
        assert_eq!(d["next_payment"], "about 12.50 € on 28 December 2026");
        assert!(d["offer"].as_str().unwrap().starts_with("-50 % until"), "{d}");
        assert_eq!(d["devices"], "1 of 3");
        assert_eq!(d["email"], "a@example.org");
    }

    /// Cancelled, ended, payment failed, refunded: said plainly, no next payment.
    #[test]
    fn states() {
        let base = json!({ "amount": 1200, "currency": "eur", "interval": "month", "subscription": true, "period_end": NOW + 10 * 86400 });
        let with = |extra: Value| {
            let mut a = base.clone();
            a.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            describe(&a, NOW, Lang::En)
        };
        let d = with(json!({ "status": "active" }));
        assert_eq!(d["status"], "active, renews on 2 January 2027");
        assert_eq!(d["next_payment"], "about 12 € on 2 January 2027");
        let d = with(json!({ "status": "active", "cancel_at_period_end": true, "cancel_at": NOW + 10 * 86400 }));
        assert!(d["status"].as_str().unwrap().contains("cancelled: ends on 2 January 2027"), "{d}");
        assert!(d["next_payment"].is_null());
        let d = with(json!({ "status": "trialing", "trial_end": NOW + 86400, "cancel_at_period_end": true }));
        assert!(d["status"].as_str().unwrap().contains("nothing will be charged"), "{d}");
        assert!(d["status"].as_str().unwrap().starts_with("free trial until"));
        assert!(with(json!({ "status": "canceled", "ended_at": NOW - 86400 }))["status"].as_str().unwrap().starts_with("ended on"));
        let d = with(json!({ "status": "past_due", "cancel_at_period_end": true, "period_end": NOW + 86400 }));
        assert!(d["status"].as_str().unwrap().contains("still owed"), "a cancelled plan with a failed payment: {d}");
        let d = with(json!({ "status": "past_due" }));
        assert!(d["status"].as_str().unwrap().contains("payment failed"));
        assert!(d["next_payment"].is_null(), "the failed payment isn't one to come: {d}");
        assert!(with(json!({ "status": "revoked" }))["status"].as_str().unwrap().contains("refunded"));
        // An offer that ended is not shown, and the next payment is the full price.
        let d = with(json!({ "status": "active", "discount": { "percent": 50, "until": NOW - 1 } }));
        assert!(d["offer"].is_null());
        assert_eq!(d["next_payment"], "about 12 € on 2 January 2027");
    }

    fn error_note_en(e: &str) -> (&'static str, String) {
        error_note(e, Lang::En)
    }

    #[test]
    fn errors_said_plainly() {
        assert_eq!(error_note_en("licence server unreachable: check your connection").0, "offline");
        assert_eq!(error_note_en("unknown licence key").0, "unknown");
        assert_eq!(error_note_en("this device is not on this licence: activate the key here first").0, "replaced");
        assert_eq!(error_note_en("too many attempts from this connection today, try again tomorrow").0, "busy");
    }

    /// The terminal shows the key and where it goes; nothing when it is hidden.
    #[test]
    fn terminal_lines() {
        let v = json!({ "mcp_plan": "MCP Agent", "status": "active", "licence_key": "AAAAA-BBBBB-CCCCC-DDDDD", "use_the_key": where_to_paste(Lang::En) });
        let l = lines(&v, Lang::En).join("\n");
        assert!(l.contains("AAAAA-BBBBB-CCCCC-DDDDD") && l.contains("I have a licence key") && l.contains("Licence key or beta code"));
    }

    /// The app's own menu labels in each language (android I18n*.kt, desktop i18n).
    #[test]
    fn where_the_key_goes_in_each_language() {
        let want = [
            (Lang::Fr, ["Réglages", "Mosaik Plus et Premium", "J’ai une clé de licence", "Débloquer", "Clé de licence ou code bêta", "Activer"]),
            (Lang::De, ["Einstellungen", "Mosaik Plus & Premium", "Ich habe einen Lizenzschlüssel", "Entsperren", "Lizenzschlüssel oder Beta-Code", "Aktivieren"]),
            (Lang::Es, ["Ajustes", "Mosaik Plus y Premium", "Tengo una clave de licencia", "Desbloquear", "Clave de licencia o código beta", "Activar"]),
            (Lang::It, ["Impostazioni", "Mosaik Plus e Premium", "Ho una chiave di licenza", "Sblocca", "Chiave di licenza o codice beta", "Attiva"]),
            (Lang::Pt, ["Configurações", "Mosaik Plus e Premium", "Tenho uma chave de licença", "Desbloquear", "Chave de licença ou código beta", "Ativar"]),
        ];
        for (l, words) in want {
            let w = where_to_paste(l);
            for x in words {
                assert!(w.contains(x), "{l:?}: {x} missing in {w}");
            }
            assert!(w.contains('3'), "{l:?}: 3 devices");
        }
    }

    /// `mosaik-mcp account` in French, German, Spanish, Italian, Portuguese: the labels, the state,
    /// the dates and the prices in the language; the key and the numbers as they are.
    #[test]
    fn the_account_in_each_language() {
        let a = json!({ "plan": "mcp_agent_monthly", "status": "trialing", "subscription": true, "trial_end": NOW + 5 * 86400, "period_end": NOW + 5 * 86400,
            "amount": 2500, "currency": "eur", "interval": "month", "interval_count": 1, "devices": { "used": 1, "max": 3 },
            "discount": { "percent": 50, "amount_off": 0, "until": NOW + 80 * 86400 } });
        let expect = [
            (Lang::Fr, "essai gratuit jusqu'au 28 décembre 2026", "25 €/mois", "environ 12,50 € le 28 décembre 2026", "Prochain paiement", "1 sur 3"),
            (Lang::De, "kostenloser Test bis 28. Dezember 2026", "25 €/Monat", "etwa 12,50 € am 28. Dezember 2026", "Nächste Zahlung", "1 von 3"),
            (Lang::Es, "prueba gratis hasta el 28 de diciembre de 2026", "25 €/mes", "unos 12,50 € el 28 de diciembre de 2026", "Próximo pago", "1 de 3"),
            (Lang::It, "prova gratuita fino al 28 dicembre 2026", "25 €/mese", "circa 12,50 € il 28 dicembre 2026", "Prossimo pagamento", "1 su 3"),
            (Lang::Pt, "teste grátis até 28 de dezembro de 2026", "25 €/mês", "cerca de 12,50 € em 28 de dezembro de 2026", "Próximo pagamento", "1 de 3"),
        ];
        for (l, status, price, next, label, devices) in expect {
            let mut d = describe(&a, NOW, l);
            assert_eq!(d["status"], status, "{l:?}");
            assert_eq!(d["price"], price, "{l:?}");
            assert_eq!(d["next_payment"], next, "{l:?}");
            assert_eq!(d["devices"], devices, "{l:?}");
            d["licence_key"] = json!("AAAAA-BBBBB-CCCCC-DDDDD");
            let text = lines(&d, l).join("\n");
            assert!(text.contains(label) && text.contains("AAAAA-BBBBB-CCCCC-DDDDD"), "{l:?}: {text}");
        }
        // The launch offer, in French.
        let plans = json!({ "plans": [{ "id": "mcp_agent_monthly", "tier": "agent", "amount": 2500, "currency": "eur", "trialDays": 7,
            "promo": { "name": "launch", "percent": 50, "firstAmount": 1250, "months": 3, "until": 1_801_440_000, "title": { "en": "Launch offer", "fr": "Offre de lancement" } } }] });
        assert_eq!(offer_line_in(&plans, Lang::Fr).unwrap(), "Offre de lancement (MCP Agent) : 12,50 €/mois les 3 premiers mois, puis 25 €/mois (7 jours gratuits d'abord), jusqu'au 31 janvier 2027");
        assert_eq!(offer_line_in(&plans, Lang::De).unwrap(), "Einführungsangebot (MCP Agent): 12,50 €/Monat in den ersten 3 Monaten, danach 25 €/Monat (zuerst 7 Tage gratis), bis 31. Januar 2027");
    }

    #[test]
    fn an_offer_cached_is_never_said_once_over() {
        let fresh = (Instant::now(), Some("Launch offer".to_string()), Some(2_000));
        assert_eq!(cached(&fresh, 1_000), Some(Some("Launch offer".into())));
        assert_eq!(cached(&fresh, 2_000), Some(None), "ended since it was read");
        if let Some(at) = Instant::now().checked_sub(Duration::from_secs(4000)) {
            assert_eq!(cached(&(at, Some("Launch offer".to_string()), None), 1_000), None, "read too long ago");
        }
        let plans = serde_json::json!({ "plans": [{ "promo": { "until": 42 } }] });
        assert_eq!(offer_until(&plans), Some(42));
    }

}
