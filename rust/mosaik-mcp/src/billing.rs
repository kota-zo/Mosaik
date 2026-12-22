//! Buying MCP Pro or MCP Agent without copying a key: a Stripe checkout page opens, and this
//! install watches its payment; once Stripe says it's paid (or its 7-day trial started), the
//! licence is claimed for this install and the plan is on. The purchase waiting is kept in the
//! data folder (purchase.json), so a restart, another client or `mosaik-mcp upgrade` again picks
//! it up where it was. The key still exists (on the page after paying, and `activate`), only as
//! a fallback.

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::core::Core;

/// The plans mosaik-mcp sells (the app's are sold in the app).
pub const MCP_PLANS: [&str; 4] = ["mcp_pro_monthly", "mcp_pro_yearly", "mcp_agent_monthly", "mcp_agent_yearly"];

/// How long a payment page is watched, and reused before a new one is opened (Stripe keeps a
/// checkout open for 24 hours).
const WATCH: Duration = Duration::from_secs(REUSE_MS as u64 / 1000);
const REUSE_MS: i64 = 23 * 3600 * 1000;

/// The checkout session in a Stripe checkout address (`…/pay/cs_live_…#…`).
pub fn session_of(url: &str) -> Option<String> {
    let i = url.find("cs_")?;
    let id: String = url[i..].chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
    (id.len() > 10).then_some(id)
}

/// The purchase being watched, as the plan tool shows it: `{plan, state, url?, error?}` with
/// state "pending", "active", "expired", "cancelled", "offline", "trial_used", "change" or "stopped".
#[derive(Default)]
pub struct Watch {
    state: Mutex<Option<Value>>,
    /// The watching thread's session, so one session has one thread.
    watching: Mutex<Option<String>>,
}

impl Watch {
    /// Whether a thread watches a purchase now (then a status needn't ask the server again).
    pub fn watched(&self) -> bool {
        self.watching.lock().unwrap().is_some()
    }

    pub fn state(&self) -> Option<Value> {
        self.state.lock().unwrap().clone()
    }

    pub fn set(&self, v: Value) {
        *self.state.lock().unwrap() = Some(v);
    }
}

fn file(dir: &Path) -> std::path::PathBuf {
    dir.join("purchase.json")
}

/// The purchase waiting in this data folder: `{plan, session, url, at}`.
pub fn pending(dir: &Path) -> Option<Value> {
    let v: Value = serde_json::from_str(&std::fs::read_to_string(file(dir)).ok()?).ok()?;
    v["session"].as_str().filter(|s| s.starts_with("cs_"))?;
    Some(v)
}

fn keep(dir: &Path, v: &Value) -> Result<(), String> {
    crate::fsx::write_private(&file(dir), v.to_string().as_bytes()).map_err(|e| format!("the purchase can't be kept in the data folder ({e})"))
}

/// Forgets the purchase waiting, only if it is still `session` (another one may have replaced it).
fn forget(dir: &Path, session: &str) {
    if pending(dir).is_some_and(|p| p["session"].as_str() == Some(session)) {
        let _ = std::fs::remove_file(file(dir));
    }
}

/// One purchase changes at a time in this process (opening, replacing, closing).
static ONE: Mutex<()> = Mutex::new(());

/// The pause before looking at a payment again: often at first (most people pay within two
/// minutes), then less (the licence server allows a few hundred looks a day per connection).
pub fn poll_pause(since: Duration) -> Duration {
    if since < Duration::from_secs(120) {
        Duration::from_secs(6)
    } else if since < Duration::from_secs(600) {
        Duration::from_secs(20)
    } else if since < Duration::from_secs(45 * 60) {
        Duration::from_secs(60)
    } else {
        // The page can still be paid until it expires: looked at now and then.
        Duration::from_secs(600)
    }
}

/// The plans and prices offered to this install (mosaik-mcp's only).
pub fn plans(core: &Core) -> Result<Value, String> {
    let s = core.engine.premium_request("/plans".into(), json!({ "product": "mcp" }).to_string()).map_err(|e| e.to_string())?;
    let mut v: Value = serde_json::from_str(&s).map_err(|e| e.to_string())?;
    // An older server lists the app's plans too: only ours here.
    if let Some(list) = v["plans"].as_array_mut() {
        list.retain(|p| p["id"].as_str().is_some_and(|id| MCP_PLANS.contains(&id)));
    }
    Ok(v)
}

/// What a claim's error means: still waiting, given up, or no network.
fn outcome(err: &str) -> &'static str {
    let e = err.to_lowercase();
    if e.contains("already had") {
        "trial_used"
    } else if e.contains("not complete") || e.contains("402") {
        "pending"
    } else if e.contains("expired") {
        "expired"
    } else if e.contains("unreachable") || e.contains("connect") || e.contains("timed out") || e.contains("dns") {
        "offline"
    } else {
        "stopped"
    }
}

/// Looks at the purchase waiting once: claims it when paid. Returns the state it is in.
pub fn poll_now(core: &Core, watch: &Watch) -> Option<Value> {
    let p = pending(&core.dir)?;
    let (plan, session) = (p["plan"].as_str().unwrap_or("").to_string(), p["session"].as_str().unwrap_or("").to_string());
    let state = match core.engine.premium_claim(session.clone()) {
        Ok(()) => {
            forget(&core.dir, &session);
            json!({ "plan": plan, "state": "active", "mcp_plan": core.engine.mcp_tier().name(), "note": "Paid (or its 7-day trial started): the plan is on here." })
        }
        Err(e) => {
            let e = e.to_string();
            match outcome(&e) {
                "pending" => json!({ "plan": plan, "state": "pending", "url": p["url"], "note": "Waiting for the payment on Stripe's page." }),
                "expired" => {
                    forget(&core.dir, &session);
                    json!({ "plan": plan, "state": "expired", "note": "The payment page expired without a payment: open a new one (plan buy, or mosaik-mcp upgrade)." })
                }
                "trial_used" => {
                    forget(&core.dir, &session);
                    json!({ "plan": plan, "state": "trial_used", "note": "Nothing was charged: this card or email already had mosaik-mcp's free trial, so that subscription was stopped. A new payment page (plan buy, or mosaik-mcp upgrade) starts the plan without a trial, its price shown before paying." })
                }
                "offline" => json!({ "plan": plan, "state": "offline", "url": p["url"], "note": "The licence server can't be reached now: the purchase is kept and looked at again when the connection is back." }),
                // Not understood: kept and looked at again (a paid purchase is never dropped here;
                // the page expires by itself within a day when nothing was paid).
                _ => json!({ "plan": plan, "state": "pending", "error": e, "url": p["url"], "note": "The licence server answered something unexpected: the purchase is kept and looked at again. If the user paid and it doesn't turn on within a few minutes, mosaik-mcp doctor, then the support address." }),
            }
        }
    };
    watch.set(state.clone());
    Some(state)
}

/// Watches the purchase waiting in the background (one thread per session), for `WATCH`.
pub fn watch_pending(core: Arc<Core>, watch: Arc<Watch>) {
    let Some(p) = pending(&core.dir) else { return };
    let session = p["session"].as_str().unwrap_or("").to_string();
    {
        let mut w = watch.watching.lock().unwrap();
        if w.as_deref() == Some(session.as_str()) {
            return;
        }
        *w = Some(session.clone());
    }
    let _ = std::thread::Builder::new().name("purchase".into()).spawn(move || {
        let start = Instant::now();
        let end = start + WATCH;
        while Instant::now() < end {
            std::thread::sleep(poll_pause(start.elapsed()));
            // Another purchase replaced this one, or it ended.
            if pending(&core.dir).and_then(|p| p["session"].as_str().map(str::to_string)).as_deref() != Some(session.as_str()) {
                break;
            }
            if let Some(st) = poll_now(&core, &watch)
                && !matches!(st["state"].as_str(), Some("pending" | "offline"))
            {
                break;
            }
        }
        let mut w = watch.watching.lock().unwrap();
        if w.as_deref() == Some(session.as_str()) {
            *w = None;
        }
    });
}

/// Opens a checkout for `plan` and watches it; returns its address. A paid plan already here is
/// changed on Stripe's page instead (one subscription, the difference prorated), never bought twice.
/// The bool: true when it is a change of the plan already paid (Stripe's page for that), false
/// for a new purchase. A payment page waiting for the same plan is given again, never a second
/// one; one waiting for another plan is closed first.
pub fn buy(core: Arc<Core>, watch: Arc<Watch>, plan: &str) -> Result<(String, bool), String> {
    // Checked first: a mistyped plan must not close the payment page already waiting.
    if !MCP_PLANS.contains(&plan) {
        return Err(format!("unknown plan {plan:?}: {}", MCP_PLANS.join(", ")));
    }
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    if core.engine.mcp_tier() == omnicore::McpTier::Free
        && let Some(p) = pending(&core.dir)
    {
        if p["plan"] == plan && crate::text::now_ms() - p["at"].as_i64().unwrap_or(0) < REUSE_MS && let Some(url) = p["url"].as_str() {
            let url = url.to_string();
            watch_pending(core, watch);
            return Ok((url, false));
        }
        let session = p["session"].as_str().unwrap_or("").to_string();
        let r = core.engine.premium_request("/checkout/expire".into(), json!({ "session": session }).to_string());
        if !r.as_ref().ok().and_then(|s| serde_json::from_str::<Value>(s).ok()).is_some_and(|v| v["expired"] == true) {
            return Err("another payment page is still open and couldn't be closed (it may have been paid): wait a minute, or close it first (plan cancel / mosaik-mcp upgrade cancel)".into());
        }
        forget(&core.dir, &session);
    }
    let change = core.engine.mcp_tier() > omnicore::McpTier::Free;
    buy_locked(core, watch, plan).map(|u| (u, change))
}

fn buy_locked(core: Arc<Core>, watch: Arc<Watch>, plan: &str) -> Result<String, String> {
    if !MCP_PLANS.contains(&plan) {
        return Err(format!("unknown plan {plan:?}: {}", MCP_PLANS.join(", ")));
    }
    if core.engine.mcp_tier() > omnicore::McpTier::Free {
        let now: Value = core.engine.premium_status().ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(Value::Null);
        if now["plan"] == plan {
            return Err(format!("{plan} is already the plan here: nothing to buy (mosaik-mcp account shows it; manage changes or cancels it)."));
        }
        let s = core.engine.premium_request("/portal".into(), json!({ "from": "mcp", "plan": plan }).to_string()).map_err(|e| e.to_string())?;
        let v: Value = serde_json::from_str(&s).map_err(|e| e.to_string())?;
        let url = v["url"].as_str().filter(|u| u.starts_with("https://")).ok_or("Stripe's page came without its address")?.to_string();
        watch.set(json!({ "plan": plan, "state": "change", "url": url, "note": "A plan is already paid here: this page changes it (one subscription; Stripe shows the difference and asks to confirm). The change shows here within a minute." }));
        return Ok(url);
    }
    let url = core.engine.premium_checkout(plan.to_string()).map_err(|e| e.to_string())?;
    let Some(session) = session_of(&url) else { return Err("the payment page came without its session".into()) };
    keep(&core.dir, &json!({ "plan": plan, "session": session, "url": url, "at": crate::text::now_ms() }))?;
    watch.set(json!({ "plan": plan, "state": "pending", "url": url }));
    watch_pending(core, watch);
    Ok(url)
}

/// The selected billing interval matters as much as the tier.
pub fn change_is_active(wanted: &str, status: &str) -> bool {
    MCP_PLANS.contains(&wanted)
        && serde_json::from_str::<Value>(status).is_ok_and(|v| v["plan"].as_str() == Some(wanted))
}

/// What closing the payment page did.
#[derive(Debug, PartialEq)]
pub enum Cancelled {
    /// No page was waiting.
    Nothing,
    /// Closed on Stripe's side: it can't be paid any more.
    Closed,
    /// Stripe didn't confirm (offline, or paid meanwhile): still watched; it may still be paid.
    Unconfirmed(String),
}

/// Gives up the purchase waiting: its page is closed on Stripe's side, and forgotten only once
/// Stripe says so.
pub fn cancel(core: &Core, watch: &Watch) -> Cancelled {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(p) = pending(&core.dir) else { return Cancelled::Nothing };
    let session = p["session"].as_str().unwrap_or("").to_string();
    let r = core.engine.premium_request("/checkout/expire".into(), json!({ "session": session }).to_string());
    let expired = r.as_ref().ok().and_then(|s| serde_json::from_str::<Value>(s).ok()).is_some_and(|v| v["expired"] == true);
    if !expired {
        let why = r.err().map(|e| e.to_string()).unwrap_or_else(|| "Stripe didn't confirm the page is closed".into());
        watch.set(json!({ "plan": p["plan"], "state": "pending", "url": p["url"], "note": format!("Not confirmed closed ({why}): the page may still be paid; it is still watched. Try cancel again in a moment.") }));
        return Cancelled::Unconfirmed(why);
    }
    forget(&core.dir, &session);
    watch.set(json!({ "plan": p["plan"], "state": "cancelled", "note": "Payment page closed: nothing was paid. mosaik-mcp upgrade opens a new one." }));
    Cancelled::Closed
}

/// Opens an address in the user's browser (best effort): false when there is none.
pub fn open(url: &str) -> bool {
    let cmd = if cfg!(target_os = "macos") {
        std::process::Command::new("open").arg(url).spawn()
    } else if cfg!(windows) {
        std::process::Command::new("cmd").args(["/C", "start", "", url]).spawn()
    } else {
        if std::env::var_os("DISPLAY").is_none() && std::env::var_os("WAYLAND_DISPLAY").is_none() {
            return false;
        }
        std::process::Command::new("xdg-open").arg(url).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn()
    };
    cmd.is_ok()
}

#[cfg(test)]
mod tests {
    #[test]
    fn sessions() {
        assert_eq!(super::session_of("https://checkout.stripe.com/c/pay/cs_live_a1B2c3D4e5F6#fidkdWxOYHwnPyd1"), Some("cs_live_a1B2c3D4e5F6".into()));
        assert_eq!(super::session_of("https://example.com/"), None);
    }

    #[test]
    fn a_plan_change_is_only_active_for_the_exact_billing_period() {
        assert!(!super::change_is_active("mcp_pro_yearly", r#"{"plan":"mcp_pro_monthly"}"#));
        assert!(!super::change_is_active("mcp_pro_yearly", "unavailable"));
        assert!(super::change_is_active("mcp_pro_yearly", r#"{"plan":"mcp_pro_yearly"}"#));
    }

    #[test]
    fn polls_slow_down() {
        use std::time::Duration;
        // 45 minutes of waiting stay well under the licence server's daily looks per connection.
        let mut t = Duration::ZERO;
        let mut n = 0;
        while t < Duration::from_secs(45 * 60) {
            t += super::poll_pause(t);
            n += 1;
        }
        assert!(n <= 80, "{n} looks");
        assert_eq!(super::poll_pause(Duration::ZERO), Duration::from_secs(6));
    }

    /// What the licence server's answers to /claim mean here.
    #[test]
    fn claim_outcomes() {
        assert_eq!(super::outcome("payment not complete"), "pending");
        assert_eq!(super::outcome("this checkout expired without a payment"), "expired");
        assert_eq!(super::outcome("licence server unreachable: check your connection"), "offline");
        assert_eq!(super::outcome("this payment is not a Mosaik plan"), "stopped");
        assert_eq!(super::outcome("this card or email already had mosaik-mcp's free trial: the subscription was stopped before anything was charged"), "trial_used");
    }
}
