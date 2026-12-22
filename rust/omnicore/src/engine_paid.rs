// The app's paid features, checked here rather than in the app's Kotlin (which a modified app
// changes with one line): messages sent on the user's behalf (a group message, the away
// message), the data of the paid features (quick replies, client cards, the Instagram
// audience), follow-ups, locked chats and Extra Privacy's protections (shield.rs).
//
// A feature's data stays when its plan ends, unreadable until the plan comes back. A locked
// chat stays locked whatever the plan: only locking a new chat needs Extra Privacy.

use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};

use crate::engine::{Engine, EngineError};

/// The start of a trial refused because the licence server couldn't be asked.
pub const TRIAL_UNREACHABLE: &str = "the trial couldn't be checked";

type R<T> = Result<T, EngineError>;

fn parse_mcp_trial_result(v: &Value) -> Result<(bool, u32), String> {
    let ok = v.get("ok").and_then(Value::as_bool);
    let left = v.get("left").and_then(Value::as_u64).and_then(|n| u32::try_from(n).ok());
    match (ok, left) {
        (Some(ok), Some(left)) => Ok((ok, left)),
        _ => Err("invalid response from the trial server".to_owned()),
    }
}

#[cfg(test)]
mod mcp_trial_response_tests {
    use super::*;

    #[test]
    fn only_complete_trial_responses_supply_authoritative_counts() {
        assert_eq!(parse_mcp_trial_result(&json!({"ok": true, "left": 0})), Ok((true, 0)));
        assert_eq!(parse_mcp_trial_result(&json!({"ok": false, "left": 0})), Ok((false, 0)));
        assert_eq!(parse_mcp_trial_result(&json!({"ok": true, "left": 14})), Ok((true, 14)));
        for malformed in [json!({}), json!({"ok": false}), json!({"left": 0}), json!({"ok": "false", "left": 0}),
            json!({"ok": true, "left": -1}), json!({"ok": true, "left": 1.5}), json!({"ok": true, "left": 4_294_967_296u64})] {
            assert!(parse_mcp_trial_result(&malformed).is_err(), "accepted {malformed}");
        }
    }
}

/// The paid features' data, by feature, and the locked chats.
pub const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS paid_item (
    feature TEXT NOT NULL,
    key     TEXT NOT NULL,
    value   TEXT NOT NULL,
    ts      INTEGER NOT NULL,
    PRIMARY KEY (feature, key)
);
CREATE TABLE IF NOT EXISTS chat_lock (
    room_id TEXT PRIMARY KEY,
    ts      INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS mcp_credit (
    kind TEXT PRIMARY KEY,
    used INTEGER NOT NULL,
    confirmed INTEGER NOT NULL DEFAULT 0 -- of these, what the licence server counted
);
"#;

// ---- mosaik-mcp's plans ----
//
// mosaik-mcp has its own tiers (premium.rs: McpTier), apart from the app's: Free, MCP Pro, MCP
// Agent. An app plan gives no paid MCP right; MCP Pro and MCP Agent include the app's Premium.
// mosaik-mcp checks them (rust/mosaik-mcp/src/plans.rs); the engine keeps the discovery credits
// of MCP Free here, in its encrypted database, and this grid: mosaik-mcp's README and SKILL.md
// repeat it word for word (checked by mosaik-mcp's tests/mcp.rs), and the site's /mcp is built from it.

/// The 30 tools of mosaik-mcp and what each tier gives: (tool, Free, MCP Pro, MCP Agent).
/// "trial sends": the 15 sends of Free's discovery pack, shared by every tool that writes.
pub const MCP_TOOLS: [(&str, &str, &str, &str); 31] = [
    ("get_status", "✓", "✓", "✓"),
    ("list_chats", "✓", "✓", "✓"),
    ("find_chats", "✓", "✓", "✓"),
    ("read_messages", "✓ (all the history)", "✓", "✓"),
    ("search_messages", "✓", "✓", "✓"),
    ("wait_for_messages", "✓", "✓", "✓"),
    ("view_media", "✓", "✓", "✓"),
    ("search_people", "✓", "✓", "✓"),
    ("start_chat", "✓ (opens a chat, sends nothing)", "✓", "✓"),
    ("explore", "✓", "✓", "✓"),
    ("login_start", "1 account per network", "up to 3 accounts per network", "unlimited accounts"),
    ("login_continue", "✓", "✓", "✓"),
    ("login_status", "✓", "✓", "✓"),
    ("logout", "✓", "✓", "✓"),
    ("plan", "✓", "✓", "✓"),
    ("voice", "✓ (settings, local model)", "✓", "✓"),
    ("send_message", "trial sends", "✓", "✓"),
    ("send_file", "trial sends", "✓", "✓"),
    ("react", "trial sends", "✓", "✓"),
    ("mark_read", "trial sends", "✓", "✓"),
    ("manage_message", "edit, delete, forward: trial sends", "✓", "✓"),
    ("manage_chat", "pin, archive, hide: ✓; other settings: trial sends", "✓", "✓"),
    ("polls", "show: ✓; vote, create, close: trial sends", "✓", "✓"),
    ("stories", "list, view: ✓; post, seen: trial sends", "✓", "✓"),
    ("voice_message", "listen (local Whisper): ✓; send: trial sends", "✓, and transcription by an API", "✓"),
    ("mosaik_call", "methods that read: ✓; methods that write: trial sends", "✓, and Ghost Mode, follow-ups, scheduled messages, reminders", "✓, and calls, away replies, bulk unfollow"),
    ("call", "list, wait, hangup: ✓; start, answer: 3 trial calls of 90 s", "as Free", "✓ (length set with limits)"),
    ("automations", "templates, test, list: ✓", "as Free", "✓: rules run (timed, keywords, away, auto-reactions, agent queue, webhooks)"),
    ("events", "list (the journal, 7 days): ✓", "as Free", "✓, and signed webhooks (retried, nothing lost)"),
    ("broadcast", "—", "—", "✓"),
    ("run_script", "—", "—", "✓"),
];

/// The grid as a Markdown table: README, SKILL.md and the site's /mcp show this text.
pub fn mcp_tools_table() -> String {
    let mut out = String::from("| Tool | Free (0 €) | MCP Pro | MCP Agent |\n|---|---|---|---|\n");
    for (tool, free, pro, agent) in MCP_TOOLS {
        out.push_str(&format!("| `{tool}` | {free} | {pro} | {agent} |\n"));
    }
    out
}

/// The discovery credits of MCP Free, for the whole life of the install (never renewed).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum McpCredit {
    /// A message, a file, a reaction or another write.
    Send,
    /// A call placed or answered, hung up after MCP_CALL_TRIAL_SECONDS.
    Call,
    /// A tool run over HTTP (/mcp), the REST API (/v1/tools) or a webhook flow.
    Trigger,
}

/// How long a trial call lasts at most: it hangs up by itself then.
pub const MCP_CALL_TRIAL_SECONDS: u64 = 90;

impl McpCredit {
    pub fn total(self) -> u32 {
        match self {
            McpCredit::Send => 15,
            McpCredit::Call => 3,
            McpCredit::Trigger => 10,
        }
    }

    fn key(self) -> &'static str {
        match self {
            McpCredit::Send => "send",
            McpCredit::Call => "call",
            McpCredit::Trigger => "trigger",
        }
    }
}

/// The discovery credits left.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct McpCredits {
    pub sends: u32,
    pub calls: u32,
    pub triggers: u32,
}

impl McpCredits {
    pub fn left(&self, kind: McpCredit) -> u32 {
        match kind {
            McpCredit::Send => self.sends,
            McpCredit::Call => self.calls,
            McpCredit::Trigger => self.triggers,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Tier {
    Plus,
    Premium,
    Privacy,
}

/// The plan each paid feature needs.
fn tier_of(feature: &str) -> Option<Tier> {
    match feature {
        "quick_replies" | "follow_ups" => Some(Tier::Plus),
        "broadcast" | "away" | "cards" | "audience" | "automations" => Some(Tier::Premium),
        "shield" | "chat_lock" | "private" => Some(Tier::Privacy),
        _ => None,
    }
}

/// The features whose data the engine keeps (`paid_items`).
const STORED: &[&str] = &["quick_replies", "cards", "audience", "automations"];

fn refused() -> EngineError {
    EngineError::msg("premium feature")
}

impl Engine {
    pub(crate) fn paid_allowed(&self, feature: &str) -> R<()> {
        let ok = match tier_of(feature) {
            Some(Tier::Plus) => crate::premium::plus(&self.dir),
            Some(Tier::Premium) => crate::premium::premium(&self.dir),
            Some(Tier::Privacy) => crate::premium::privacy(&self.dir),
            None => false,
        };
        if ok { Ok(()) } else { Err(refused()) }
    }

    fn stored(&self, feature: &str) -> R<()> {
        if STORED.contains(&feature) { self.paid_allowed(feature) } else { Err(refused()) }
    }

    /// The locked chats, whatever the plan.
    pub(crate) fn locked_chats(&self) -> Vec<String> {
        let db = self.inbox.db();
        db.prepare("SELECT room_id FROM chat_lock")
            .and_then(|mut st| st.query_map([], |r| r.get::<_, String>(0)).map(|rows| rows.flatten().collect()))
            .unwrap_or_default()
    }
}

impl Engine {
    /// mosaik-mcp's own state kept in the engine's encrypted database (its remote MCP's clients
    /// and token hashes, its relay key): `mcp.<key>`. Not exported to the apps.
    pub fn mcp_state(&self, key: &str) -> Option<String> {
        self.inbox.setting(&format!("mcp.{key}"))
    }

    /// Err: not kept (disk full, database locked): the caller must not say it is done.
    pub fn set_mcp_state(&self, key: &str, value: &str) -> R<()> {
        Ok(self.inbox.try_set_setting(&format!("mcp.{key}"), value)?)
    }

    /// This install's signed licence token, for mosaik-mcp's relay ("" without one).
    pub fn mcp_licence_token(&self) -> String {
        crate::premium::licence_token(&self.dir)
    }

    /// The app's tier of this install.
    pub fn app_tier(&self) -> crate::premium::AppTier {
        crate::premium::app_tier(&self.dir)
    }

    /// mosaik-mcp's tier of this install: Free without an MCP plan, whatever the app's plan.
    pub fn mcp_tier(&self) -> crate::premium::McpTier {
        crate::premium::mcp_tier(&self.dir)
    }

    fn credit_used(&self, kind: McpCredit) -> u32 {
        self.inbox.db().query_row("SELECT used FROM mcp_credit WHERE kind=?", [kind.key()], |r| r.get::<_, i64>(0)).optional().ok().flatten().unwrap_or(0).max(0) as u32
    }

    /// The discovery credits left (MCP Free).
    pub fn mcp_credits(&self) -> McpCredits {
        let left = |k: McpCredit| k.total().saturating_sub(self.credit_used(k));
        McpCredits { sends: left(McpCredit::Send), calls: left(McpCredit::Call), triggers: left(McpCredit::Trigger) }
    }

    /// Takes one discovery credit: how many are left after it, or an error when none is.
    ///
    /// Counted here and, when this build has a licence server, there too, by the messaging
    /// accounts connected (a fingerprint of each, never the number or the username): a new data
    /// folder or a reset of this database doesn't give the pack again. The server unreachable, no
    /// trial is taken (sending needs the network anyway).
    pub fn mcp_credit_take(&self, kind: McpCredit) -> R<u32> {
        let left_here = self.credit_take_here(kind)?;
        match self.trial_on_server(kind, "take") {
            Ok(None) => Ok(left_here),
            Ok(Some((true, left))) => {
                self.credit_used_at_least(kind, kind.total().saturating_sub(left));
                Ok(left.min(left_here))
            }
            Ok(Some((false, _))) => {
                self.credit_used_at_least(kind, kind.total());
                Err(EngineError::msg("no discovery credit left"))
            }
            Err(e) => {
                self.credit_undo_here(kind);
                Err(EngineError::msg(format!("{TRIAL_UNREACHABLE}: {e}")))
            }
        }
    }

    fn credit_take_here(&self, kind: McpCredit) -> R<u32> {
        let db = self.inbox.db();
        // One statement: two calls at once can't both take the last one.
        let n = db.execute(
            "INSERT INTO mcp_credit (kind, used) VALUES (?1, 1) ON CONFLICT (kind) DO UPDATE SET used = used + 1 WHERE used < ?2",
            params![kind.key(), kind.total()],
        )?;
        if n == 0 {
            return Err(EngineError::msg("no discovery credit left"));
        }
        let used: i64 = db.query_row("SELECT used FROM mcp_credit WHERE kind=?", [kind.key()], |r| r.get(0))?;
        Ok(kind.total().saturating_sub(used.max(0) as u32))
    }

    /// What the server counted, kept here so that the figures shown follow it.
    fn credit_used_at_least(&self, kind: McpCredit, used: u32) {
        let done = self.inbox.db().execute(
            "INSERT INTO mcp_credit (kind, used, confirmed) VALUES (?1, ?2, ?2) ON CONFLICT (kind) DO UPDATE SET used = MAX(used, ?2), confirmed = MAX(confirmed, ?2)",
            params![kind.key(), used.min(kind.total())],
        );
        if let Err(e) = done {
            log::warn!("discovery credits not kept: {e}");
        }
    }

    /// A credit counted here only, for a request that failed: it goes, but never under what the
    /// server counted meanwhile (for another request at the same time).
    fn credit_undo_here(&self, kind: McpCredit) {
        let _ = self.inbox.db().execute("UPDATE mcp_credit SET used = MAX(used - 1, confirmed) WHERE kind=? AND used > 0", [kind.key()]);
    }

    fn credit_give_back_here(&self, kind: McpCredit) {
        let _ = self.inbox.db().execute("UPDATE mcp_credit SET used = used - 1, confirmed = MIN(confirmed, used - 1) WHERE kind=? AND used > 0", [kind.key()]);
    }

    /// Gives back a credit taken for something that then failed (nothing was sent).
    pub fn mcp_credit_give_back(&self, kind: McpCredit) {
        self.credit_give_back_here(kind);
        // Taken back there or refused (given back too often): what the server counts holds.
        if let Ok(Some((_, left))) = self.trial_on_server(kind, "give_back") {
            self.credit_used_at_least(kind, kind.total().saturating_sub(left));
        }
    }

    /// The fingerprints of the messaging accounts connected: PBKDF2 of the network and the
    /// account's ID, so that the server can tell them apart without learning them.
    fn trial_accounts(&self) -> Vec<String> {
        let v: Value = self.networks().ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        let mut out = vec![];
        for n in v.as_array().into_iter().flatten() {
            let net = n["id"].as_str().unwrap_or_default();
            for l in n["logins"].as_array().into_iter().flatten() {
                let id = l["id"].as_str().unwrap_or_default();
                if id.is_empty() || id == "demo" {
                    continue;
                }
                let mut k = [0u8; 32];
                pbkdf2::pbkdf2_hmac::<sha2::Sha256>(format!("{net}:{id}").as_bytes(), b"mosaik-mcp-trial-v1", 20_000, &mut k);
                out.push(k.iter().map(|b| format!("{b:02x}")).collect());
            }
        }
        out.sort();
        out.dedup();
        out
    }

    /// The licence server's count: `None` when this build has none, else (taken, left).
    fn trial_on_server(&self, kind: McpCredit, op: &str) -> Result<Option<(bool, u32)>, String> {
        if crate::server::base().is_none() {
            return Ok(None);
        }
        let body = json!({ "install": crate::premium::install_id(&self.dir), "kind": kind.key(), "accounts": self.trial_accounts(), "op": op });
        let v = self.rt.block_on(crate::premium::post("/mcp/trial", body))?;
        // A missing or invalid response is a temporary error, not an exhausted trial.
        parse_mcp_trial_result(&v).map(Some)
    }

    /// Speech to text with the local model for mosaik-mcp, where it is in every tier (the app's
    /// `transcribe` stays Premium). Not exported to the apps.
    pub fn mcp_transcribe(&self, model: String, pcm: String, language: String) -> R<String> {
        self.transcribe_here(String::new(), String::new(), model, pcm, language)
    }
}

/// `{key: value}` from the app's JSON (an object of strings; other values as their JSON).
fn items_of(json: &str) -> R<Vec<(String, String)>> {
    let v: Value = serde_json::from_str(json).map_err(|e| EngineError::msg(e.to_string()))?;
    let o = v.as_object().ok_or_else(|| EngineError::msg("expected an object"))?;
    Ok(o.iter().map(|(k, v)| (k.clone(), v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string()))).collect())
}

#[uniffi::export]
impl Engine {
    /// A text sent by a paid feature (`broadcast`, `away`): refused without its plan, otherwise
    /// sent as `send_text` does.
    pub fn send_paid_text(&self, feature: String, room_id: String, text: String) -> R<String> {
        self.paid_allowed(&feature)?;
        self.send_text(room_id, text, String::new())
    }

    /// A file sent by a paid feature (`broadcast`): refused without its plan, otherwise sent as
    /// `send_file` does.
    pub fn send_paid_file(&self, feature: String, room_id: String, path: String) -> R<String> {
        self.paid_allowed(&feature)?;
        self.send_file(room_id, path, String::new())
    }

    // ---- The paid features' data ----

    /// A paid feature's data (`quick_replies`, `cards` by chat, `audience` by account), as
    /// `{key: value}`: refused without its plan.
    pub fn paid_items(&self, feature: String) -> R<String> {
        self.stored(&feature)?;
        let db = self.inbox.db();
        let mut st = db.prepare("SELECT key, value FROM paid_item WHERE feature=? ORDER BY ts, rowid")?;
        let mut out = serde_json::Map::new();
        for row in st.query_map([&feature], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
            let (k, v) = row?;
            out.insert(k, Value::String(v));
        }
        Ok(Value::Object(out).to_string())
    }

    /// A paid feature's items kept here, even after its plan ended: reading one's own items
    /// unlocks nothing (they don't run), and they can be seen before being removed.
    pub fn paid_items_kept(&self, feature: String) -> R<String> {
        if !STORED.contains(&feature.as_str()) {
            return self.paid_items(feature);
        }
        let db = self.inbox.db();
        let mut st = db.prepare("SELECT key, value FROM paid_item WHERE feature=? ORDER BY ts, rowid")?;
        let mut out = serde_json::Map::new();
        for row in st.query_map([&feature], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
            let (k, v) = row?;
            out.insert(k, Value::String(v));
        }
        Ok(Value::Object(out).to_string())
    }

    /// One item of a paid feature ("" when there is none): refused without its plan.
    pub fn paid_item(&self, feature: String, key: String) -> R<String> {
        self.stored(&feature)?;
        Ok(self.inbox.db().query_row("SELECT value FROM paid_item WHERE feature=? AND key=?", params![feature, key], |r| r.get(0)).optional()?.unwrap_or_default())
    }

    /// Keeps one item of a paid feature (refused without its plan), or forgets it (an empty
    /// `value`, whatever the plan).
    pub fn set_paid_item(&self, feature: String, key: String, value: String) -> R<()> {
        // Removing one's own item unlocks nothing: allowed after the plan ended too.
        if !(value.is_empty() && STORED.contains(&feature.as_str())) {
            self.stored(&feature)?;
        }
        let db = self.inbox.db();
        if value.is_empty() {
            db.execute("DELETE FROM paid_item WHERE feature=? AND key=?", params![feature, key])?;
        } else {
            db.execute(
                "INSERT INTO paid_item (feature, key, value, ts) VALUES (?1, ?2, ?3, ?4) ON CONFLICT (feature, key) DO UPDATE SET value=excluded.value",
                params![feature, key, value, crate::inbox::now_ms()],
            )?;
        }
        Ok(())
    }

    /// Replaces a paid feature's whole data (the quick replies' order): refused without its plan.
    pub fn set_paid_items(&self, feature: String, items_json: String) -> R<()> {
        self.stored(&feature)?;
        let items = items_of(&items_json)?;
        let mut db = self.inbox.db();
        let tx = db.transaction()?;
        tx.execute("DELETE FROM paid_item WHERE feature=?", [&feature])?;
        let now = crate::inbox::now_ms();
        for (i, (k, v)) in items.iter().enumerate() {
            tx.execute("INSERT OR REPLACE INTO paid_item (feature, key, value, ts) VALUES (?1, ?2, ?3, ?4)", params![feature, k, v, now + i as i64])?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Once per feature, whatever the plan: what older versions kept in the app (`{key:
    /// value}`; for `chat_lock`, `{room_id: ""}`) comes into the engine. Items already here stay.
    /// A user whose plan ended keeps their data this way (unreadable until the plan is back).
    pub fn paid_import(&self, feature: String, items_json: String) -> R<()> {
        if !STORED.contains(&feature.as_str()) && feature != "chat_lock" {
            return Err(refused());
        }
        let items = items_of(&items_json)?;
        let done = format!("paid.imported.{feature}");
        if self.inbox.setting(&done).is_some() {
            return Err(EngineError::msg("already imported"));
        }
        let mut db = self.inbox.db();
        let tx = db.transaction()?;
        let now = crate::inbox::now_ms();
        for (i, (k, v)) in items.iter().enumerate() {
            if feature == "chat_lock" {
                tx.execute("INSERT OR IGNORE INTO chat_lock (room_id, ts) VALUES (?1, ?2)", params![k, now])?;
            } else {
                tx.execute("INSERT OR IGNORE INTO paid_item (feature, key, value, ts) VALUES (?1, ?2, ?3, ?4)", params![feature, k, v, now + i as i64])?;
            }
        }
        tx.execute("INSERT OR REPLACE INTO setting (key, value) VALUES (?1, '1')", [&done])?;
        tx.commit()?;
        Ok(())
    }

    /// How many of these items (`{key: value}`) the engine holds as they are, whatever the plan:
    /// the app deletes its old copy only when all of them are here. Tells nothing the app
    /// didn't give.
    pub fn paid_verify(&self, feature: String, items_json: String) -> u32 {
        let Ok(items) = items_of(&items_json) else { return 0 };
        let db = self.inbox.db();
        items
            .iter()
            .filter(|(k, v)| {
                if feature == "chat_lock" {
                    db.query_row("SELECT EXISTS (SELECT 1 FROM chat_lock WHERE room_id=?)", [k], |r| r.get::<_, bool>(0)).unwrap_or(false)
                } else {
                    db.query_row("SELECT value FROM paid_item WHERE feature=? AND key=?", params![feature, k], |r| r.get::<_, String>(0)).ok().as_deref() == Some(v.as_str())
                }
            })
            .count() as u32
    }

    // ---- Locked chats ----

    /// The locked chats, whatever the plan (a lock never opens because a plan ended): `[room_id]`.
    pub fn chat_locks(&self) -> String {
        json!(self.locked_chats()).to_string()
    }

    /// Locks a chat (Extra Privacy) or takes its lock away (always allowed).
    pub fn set_chat_lock(&self, room_id: String, on: bool) -> R<()> {
        if on {
            self.paid_allowed("chat_lock")?;
            self.inbox.db().execute("INSERT OR IGNORE INTO chat_lock (room_id, ts) VALUES (?1, ?2)", params![room_id, crate::inbox::now_ms()])?;
        } else {
            self.inbox.db().execute("DELETE FROM chat_lock WHERE room_id=?", [&room_id])?;
        }
        Ok(())
    }

    // ---- Follow-ups ----

    /// One-to-one chats whose last message is the user's (`mine`: waiting for an answer) or the
    /// other person's (waiting for the user), at least `min_days` old and less than 180 days,
    /// newest first: `[room_id]`. Plus.
    pub fn follow_ups(&self, mine: bool, min_days: u32) -> R<String> {
        self.paid_allowed("follow_ups")?;
        let now = crate::inbox::now_ms();
        let db = self.inbox.db();
        // The chat's last real message: one shown (not deleted, not hidden here) and, when it is
        // the user's, one the network took (a send that failed or is still going is no answer).
        let mut st = db.prepare(
            "SELECT r.room_id FROM room r JOIN event ev ON ev.event_id = (
                 SELECT e.event_id FROM event e WHERE e.room_id = r.room_id AND e.state_key IS NULL AND e.redacted = 0
                   AND e.type IN ('m.room.message', 'm.sticker', 'org.matrix.msc3381.poll.start')
                   AND e.event_id NOT IN (SELECT event_id FROM hidden)
                   AND NOT (e.sender = ?1 AND e.status IN ('pending', 'failed'))
                 ORDER BY e.ts DESC, e.rowid DESC LIMIT 1)
             WHERE r.kind='chat' AND r.is_dm=1 AND r.is_request=0 AND r.server='' AND r.last_ts > 0
               AND (ev.sender = ?1) = ?2 AND ev.ts <= ?3 AND ev.ts > ?4
             ORDER BY ev.ts DESC",
        )?;
        let ids: Vec<String> = st
            .query_map(params![crate::inbox::ME, mine, now - min_days as i64 * 86_400_000, now - 180 * 86_400_000], |r| r.get::<_, String>(0))?
            .flatten()
            .filter(|r| !self.inbox.private.has(r))
            .collect();
        Ok(json!(ids).to_string())
    }

    // ---- Extra Privacy's protections (shield.rs) ----

    /// A text to send with its links cleaned: `{text, n}` (n: links changed). Unchanged
    /// without Extra Privacy.
    pub fn shield_clean_text(&self, text: String) -> String {
        if self.paid_allowed("shield").is_err() {
            return json!({ "text": text, "n": 0 }).to_string();
        }
        let (text, n) = crate::shield::clean_text(&text);
        json!({ "text": text, "n": n }).to_string()
    }

    /// A link to open, cleaned (unchanged without Extra Privacy).
    pub fn shield_clean_link(&self, url: String) -> String {
        if self.paid_allowed("shield").is_err() { url } else { crate::shield::clean_link(&url) }
    }

    /// Whether a sign-in page's request only tracks the visitor (false without Extra Privacy).
    pub fn shield_is_tracker(&self, url: String) -> bool {
        self.paid_allowed("shield").is_ok() && crate::shield::is_tracker(&url)
    }

    /// Whether a link's picture comes from a third party's server (false without Extra Privacy).
    pub fn shield_hides_preview(&self, url: String) -> bool {
        self.paid_allowed("shield").is_ok() && crate::shield::hides_preview(&url)
    }

    /// A JPEG, PNG or WebP copied to `to` without its place, device and date: false without
    /// Extra Privacy or when it can't be cleaned (the app then sends the original).
    pub fn shield_clean_file(&self, from: String, to: String) -> bool {
        self.paid_allowed("shield").is_ok() && crate::shield::clean_file(&from, &to)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inbox::ChangeListener;
    use crate::premium::with_tier;
    use std::sync::Arc;

    struct Sink;
    impl ChangeListener for Sink {
        fn on_change(&self, _change_json: String) {}
    }

    fn refused(r: R<String>) -> bool {
        matches!(r, Err(e) if e.to_string().contains("premium feature"))
    }

    /// The discovery credits: kept in the engine's database, taken one by one down to zero,
    /// given back, and there again when the engine opens again.
    #[test]
    fn mcp_discovery_credits() {
        let dir = std::env::temp_dir().join(format!("omnicore-credits-{}", crate::engine::session_id()));
        {
            let e = Engine::open(dir.to_string_lossy().into(), Arc::new(Sink)).unwrap();
            assert_eq!(e.mcp_credits(), McpCredits { sends: 15, calls: 3, triggers: 10 });
            for left in (0..15).rev() {
                assert_eq!(e.mcp_credit_take(McpCredit::Send).unwrap(), left);
            }
            assert!(e.mcp_credit_take(McpCredit::Send).is_err(), "the 16th send");
            e.mcp_credit_give_back(McpCredit::Send);
            assert_eq!(e.mcp_credits().sends, 1);
            for left in [2, 1, 0] {
                assert_eq!(e.mcp_credit_take(McpCredit::Call).unwrap(), left);
            }
            assert!(e.mcp_credit_take(McpCredit::Call).is_err(), "the 4th call");
            assert_eq!(e.mcp_credit_take(McpCredit::Trigger).unwrap(), 9);
        }
        let e = Engine::open(dir.to_string_lossy().into(), Arc::new(Sink)).unwrap();
        assert_eq!(e.mcp_credits(), McpCredits { sends: 1, calls: 0, triggers: 9 });
        // In the encrypted inbox.db, not in a file of its own.
        assert!(!std::fs::read_dir(&dir).unwrap().flatten().any(|f| f.file_name().to_string_lossy().contains("credit")));
        drop(e);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An app plan gives no MCP tier; an MCP plan includes the app's Premium.
    #[test]
    fn mcp_tiers_apart_from_the_app() {
        use crate::premium::{AppTier, McpTier, with_tiers};
        let dir = std::env::temp_dir().join(format!("omnicore-tiers-{}", crate::engine::session_id()));
        let e = Engine::open(dir.to_string_lossy().into(), Arc::new(Sink)).unwrap();
        with_tiers("premium", "", || {
            assert_eq!(e.app_tier(), AppTier::Premium);
            assert_eq!(e.mcp_tier(), McpTier::Free);
        });
        with_tiers("premium", "pro", || {
            assert_eq!(e.mcp_tier(), McpTier::Pro);
            assert!(e.paid_allowed("automations").is_ok(), "MCP Pro includes the app's Premium");
        });
        assert_eq!(McpTier::Agent.app_tier(), AppTier::Premium);
        assert_eq!(MCP_TOOLS.len(), 31);
        assert_eq!(mcp_tools_table().lines().count(), 33);
        drop(e);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_failed_request_never_undoes_what_the_server_counted() {
        let dir = std::env::temp_dir().join(format!("omnicore-credit-race-{}", crate::engine::session_id()));
        let e = Engine::open(dir.to_string_lossy().into(), Arc::new(Sink)).unwrap();
        let kind = McpCredit::Trigger;
        e.credit_take_here(kind).unwrap(); // A, still waiting for the server
        e.credit_take_here(kind).unwrap(); // B
        e.credit_used_at_least(kind, 6); // B's answer: 6 used in all
        e.credit_undo_here(kind); // A failed
        assert_eq!(e.credit_used(kind), 6);
        e.credit_give_back_here(kind);
        assert_eq!(e.credit_used(kind), 5);
        drop(e);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn gallery_pages_and_messages_by_id() {
        let dir = std::env::temp_dir().join(format!("omnicore-gallery-{}", crate::engine::session_id()));
        let e = Engine::open(dir.to_string_lossy().into(), Arc::new(Sink)).unwrap();
        let (room, _) = e.inbox.room_for("whatsapp", "33600000000@s.whatsapp.net", "33677777778@s.whatsapp.net", true, "Eve");
        let ids: Vec<String> = (0..7).map(|n| {
            let id = format!("p{n}");
            e.inbox.add_message("whatsapp", crate::inbox::NewMessage { room: &room, remote_id: &id, remote_sender: "x", mine: false, ts: 1000, content: json!({ "msgtype": "m.image", "body": "Photo" }), status: "", live: false }).unwrap()
        }).collect();
        e.inbox.db().execute("INSERT INTO hidden (event_id) VALUES (?)", [&ids[0]]).unwrap();
        let (mut seen, mut ts, mut id) = (vec![], 0, String::new());
        loop {
            let page: Vec<Value> = serde_json::from_str(&e.room_media_from(room.clone(), "media".into(), ts, id.clone(), 2).unwrap()).unwrap();
            let Some(last) = page.last() else { break };
            (ts, id) = (last["ts"].as_i64().unwrap(), last["id"].as_str().unwrap().to_string());
            seen.extend(page.iter().map(|m| m["id"].as_str().unwrap().to_string()));
        }
        seen.sort();
        let mut shown = ids[1..].to_vec();
        shown.sort();
        assert_eq!(seen, shown);
        // By ID, whatever came after; the hidden one is left out.
        let some: Vec<Value> = serde_json::from_str(&e.messages_of(room.clone(), json!([ids[0], ids[1], "$unknown"]).to_string()).unwrap()).unwrap();
        assert_eq!(some.len(), 1);
        assert_eq!(some[0]["id"], json!(ids[1]));
        // Two reminders of the same millisecond stay two.
        with_tier("plus", || {
            let (a, b) = (e.reminder_add(room.clone(), "Eve".into(), "a".into(), 1).unwrap(), e.reminder_add(room.clone(), "Eve".into(), "b".into(), 1).unwrap());
            assert_ne!(a, b);
            assert!(e.reminder_take(a).contains("\"a\""));
            assert_eq!(e.reminder_take(a), "");
            assert!(e.reminders().contains("\"b\""));
        });
        drop(e);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn follow_ups_skip_failed_and_hidden_lines() {
        let dir = std::env::temp_dir().join(format!("omnicore-follow-{}", crate::engine::session_id()));
        let e = Engine::open(dir.to_string_lossy().into(), Arc::new(Sink)).unwrap();
        let (room, _) = e.inbox.room_for("whatsapp", "33600000000@s.whatsapp.net", "33677777777@s.whatsapp.net", true, "Eve");
        let old = crate::inbox::now_ms() - 5 * 86_400_000;
        let add = |id: &str, mine: bool, ts: i64, status: &str| {
            e.inbox.add_message("whatsapp", crate::inbox::NewMessage { room: &room, remote_id: id, remote_sender: "x", mine, ts, content: json!({ "msgtype": "m.text", "body": id }), status, live: false }).unwrap()
        };
        add("theirs", false, old, "");
        add("failed", true, old + 1000, "failed");
        let hidden = add("hidden", true, old + 2000, "sent");
        e.inbox.db().execute("INSERT INTO hidden (event_id) VALUES (?)", [&hidden]).unwrap();
        with_tier("premium", || {
            assert!(e.follow_ups(false, 1).unwrap().contains(&room), "waiting for the user");
            assert!(!e.follow_ups(true, 1).unwrap().contains(&room));
        });
        drop(e);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn paid_sends_need_their_plan() {
        let dir = std::env::temp_dir().join(format!("omnicore-paid-{}", crate::engine::session_id()));
        let e = Engine::open(dir.to_string_lossy().into(), Arc::new(Sink)).unwrap();
        let (room, _) = e.inbox.room_for("whatsapp", "33600000000@s.whatsapp.net", "33655555555@s.whatsapp.net", true, "Dan");
        for tier in ["", "plus"] {
            with_tier(tier, || {
                assert!(refused(e.send_paid_text("broadcast".into(), room.clone(), "hi".into())), "group message on {tier:?}");
                assert!(refused(e.send_paid_text("away".into(), room.clone(), "hi".into())), "away message on {tier:?}");
                assert!(refused(e.send_paid_file("broadcast".into(), room.clone(), "/nonexistent.jpg".into())));
            });
        }
        with_tier("premium", || {
            // Past the plan's check (no account is connected here, so the send itself fails).
            assert!(!refused(e.send_paid_text("broadcast".into(), room.clone(), "hi".into())));
            assert!(!refused(e.send_paid_text("away".into(), room.clone(), "hi".into())));
            // An unknown feature is never a way around the check.
            assert!(refused(e.send_paid_text("anything".into(), room.clone(), "hi".into())));
        });
        drop(e);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
