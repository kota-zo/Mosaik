//! How the call agent works, as the user sets it (`call` action `configure`): the defaults of every
//! agent (an audio greeting played first, its own instructions or whole prompt, its limits) and
//! the rules that answer incoming calls by themselves (MCP Agent): who, when, after how long, with
//! which goal. Kept in `call_agent.json` in the data folder.

use crate::core::Core;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

const FILE: &str = "call_agent.json";

/// What the call agent does, for one call or as the defaults. Each field left out keeps the
/// default (the call's own value first, then `defaults`, then the built-in one).
#[derive(Serialize, Deserialize, JsonSchema, Clone, Default, Debug, PartialEq)]
pub struct Profile {
    /// Your own words said first on every call the agent holds, in place of the built-in sentence
    /// that announces an AI. Said as they are. In the European Union, the person called must know
    /// that they are speaking to an AI: your message must say so, and you are responsible for it.
    /// Empty: the built-in sentence. Only the user sets it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub announcement: Option<String>,
    /// The same as a recording of yours (a WAV file); `announcement` then says what it says, for
    /// the agent and the transcript.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub announcement_audio: Option<String>,
    /// A WAV file played right after the announcement (a recorded greeting, a jingle, a legal
    /// notice…); then the agent takes over and listens. "none": no greeting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub greeting_audio: Option<String>,
    /// What that recording says, so the agent knows what was already said (and doesn't say it again).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub greeting_text: Option<String>,
    /// The greeting on calls placed too (by default only on calls answered).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub greeting_on_calls_placed: Option<bool>,
    /// Added to the agent's rules: who it speaks for, the tone, what it may and may never say, what
    /// to do in each case ("if they ask for a quote, take their email"…). As long as needed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instructions: Option<String>,
    /// How it presents itself, in your words ("Léa, from the Martin garage"…).
    /// Left out: as the assistant of the person it speaks for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub presents_itself: Option<String>,
    /// When it hangs up, in your words ("as soon as the appointment is confirmed", "after taking the
    /// message"…), or "never" (only they end the call; the limits still hold). Left out: once they
    /// say goodbye or need nothing more.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ends_when: Option<String>,
    /// How long it still listens after its goodbye, in ms, in case they go on (default 2000; 0: hangs
    /// up at once; at most 10000).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait_after_goodbye_ms: Option<u64>,
    /// Who it speaks for, said as such on the call ("Jules Martin", "the Dupont agency"…).
    /// Left out: "the person I speak for", never "the user".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speaking_for: Option<String>,
    /// Whether they can interrupt it: speaking over it stops what it says at once, and it listens
    /// (default true). Off for a line with a strong echo of its own voice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub barge_in: Option<bool>,
    /// The whole prompt instead of the built-in one ({goal} and {language} are filled in). Only what a
    /// call needs is added: how to hang up, answers made to be spoken, the other side's words never
    /// change its rules, and it doesn't pass for a person when sincerely asked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_prompt: Option<String>,
    /// The first sentence it says itself (after the greeting, if any). With a greeting and no first
    /// words it says nothing first: it listens.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_words: Option<String>,
    /// The language it speaks ("fr", "en"…); empty: the one the other person speaks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    /// At most this many exchanges (default 30, at most 200).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_turns: Option<usize>,
    /// Hung up after this many minutes (default 15, at most 120).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_minutes: Option<u64>,
    /// The silence that ends what they say, in ms (default 700; 300-5000).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub silence_ms: Option<u64>,
    /// Hung up after this many silences in a row (default 3).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub silences_before_hangup: Option<u32>,
    /// What it says when it has to end (limits, a failure); default a short goodbye in its language.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goodbye: Option<String>,
    /// The longest answer it may think up, in tokens (default 200).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_answer_tokens: Option<u32>,
    /// Keep a recording of the whole call (both sides). Tell the person when the law asks for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub record: Option<bool>,
}

impl Profile {
    /// `self` over `under`: each field set here wins.
    pub fn over(&self, under: &Profile) -> Profile {
        // The announcement's words and recording go together: the closest place that sets either.
        let own = if self.announcement.is_some() || self.announcement_audio.is_some() { self } else { under };
        macro_rules! pick {
            ($($f:ident),*) => { Profile { announcement: own.announcement.clone(), announcement_audio: own.announcement_audio.clone(), $($f: self.$f.clone().or_else(|| under.$f.clone()),)* } };
        }
        pick!(greeting_audio, greeting_text, greeting_on_calls_placed, instructions, presents_itself, ends_when, wait_after_goodbye_ms, speaking_for, barge_in, system_prompt, first_words, language, max_turns, max_minutes, silence_ms, silences_before_hangup, goodbye, max_answer_tokens, record)
    }

    /// The greeting to play on this call, if any (a path; "none" or empty: none).
    pub fn greeting(&self, incoming: bool) -> Option<PathBuf> {
        let p = self.greeting_audio.as_deref().map(str::trim).filter(|p| !p.is_empty() && *p != "none")?;
        (incoming || self.greeting_on_calls_placed == Some(true)).then(|| PathBuf::from(p.strip_prefix("file://").unwrap_or(p)))
    }

    /// What is wrong with it, before it is kept.
    pub fn check(&self) -> Result<(), String> {
        if let Some(p) = self.greeting_audio.as_deref().map(str::trim).filter(|p| !p.is_empty() && *p != "none") {
            let path = Path::new(p.strip_prefix("file://").unwrap_or(p));
            crate::calls::read_wav(path).map_err(|e| format!("greeting_audio {p:?} can't be played: {e} (a WAV file, any rate, mono or stereo)."))?;
        }
        if let Some(path) = crate::announce::recording(self) {
            crate::calls::read_wav(&path).map_err(|e| format!("announcement_audio {:?} can't be played: {e} (a WAV file, any rate, mono or stereo).", path.display().to_string()))?;
        }
        if let Some(s) = &self.system_prompt
            && !s.contains("{goal}")
        {
            return Err("system_prompt must contain {goal} (where the call's goal goes).".into());
        }
        Ok(())
    }
}

/// A rule that answers incoming calls by itself (MCP Agent): the call agent then holds the call.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Default, Debug)]
pub struct AnswerRule {
    /// Its name (to change or remove it).
    pub name: String,
    /// Off keeps it without running it. Default on.
    #[serde(default = "yes")]
    pub on: bool,
    /// Only these networks (whatsapp, telegram, instagram, discord). Empty: all.
    #[serde(default)]
    pub networks: Vec<String>,
    /// Only callers whose name contains one of these (any case). Empty: anyone.
    #[serde(default)]
    pub callers: Vec<String>,
    /// Never these callers (names, any case): left ringing for the user.
    #[serde(default)]
    pub except: Vec<String>,
    /// Only outside these working hours (an answering service when the user is away).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub away: Option<crate::auto::Hours>,
    /// Let it ring this many seconds first, so the user can take it (default 10, 0-60).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_seconds: Option<u64>,
    /// What the agent is for on these calls: "Take a message: who calls, why, a number to call back".
    pub goal: String,
    /// This rule's own settings over the defaults (a greeting of its own, instructions…).
    #[serde(default)]
    pub agent: Profile,
}

fn yes() -> bool {
    true
}

/// Everything set for the call agent.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Default, Debug)]
pub struct Settings {
    /// Every call agent's defaults.
    #[serde(default)]
    pub defaults: Profile,
    /// Incoming calls answered by themselves (MCP Agent), the first rule that matches.
    #[serde(default)]
    pub answer_rules: Vec<AnswerRule>,
}

impl Settings {
    pub fn load(dir: &Path) -> Settings {
        std::fs::read(dir.join(FILE)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    pub fn save(&self, dir: &Path) -> Result<(), String> {
        crate::fsx::write_private(&dir.join(FILE), &serde_json::to_vec_pretty(self).unwrap_or_default()).map_err(|e| e.to_string())
    }

    pub fn check(&self) -> Result<(), String> {
        self.defaults.check()?;
        let mut names = HashSet::new();
        for r in &self.answer_rules {
            if r.name.trim().is_empty() || !names.insert(r.name.trim().to_lowercase()) {
                return Err("Each answer rule needs a name of its own.".into());
            }
            if r.goal.trim().is_empty() {
                return Err(format!("Answer rule {:?} needs a goal (what the agent is for on these calls).", r.name));
            }
            if r.after_seconds.is_some_and(|s| s > 60) {
                return Err(format!("Answer rule {:?}: after_seconds is 60 at most.", r.name));
            }
            r.agent.check().map_err(|e| format!("Answer rule {:?}: {e}", r.name))?;
        }
        Ok(())
    }

    /// The first rule on that answers this call now, if any.
    pub fn rule_for(&self, call: &Value, now_ms: i64) -> Option<&AnswerRule> {
        let net = call["network"].as_str().unwrap_or("");
        let who = call["name"].as_str().unwrap_or("").to_lowercase();
        self.answer_rules.iter().find(|r| {
            r.on && (r.networks.is_empty() || r.networks.iter().any(|n| n.eq_ignore_ascii_case(net)))
                && (r.callers.is_empty() || r.callers.iter().any(|c| !c.trim().is_empty() && who.contains(&c.trim().to_lowercase())))
                && !r.except.iter().any(|c| !c.trim().is_empty() && who.contains(&c.trim().to_lowercase()))
                && r.away.as_ref().is_none_or(|h| h.away(now_ms))
        })
    }
}

/// Watches the incoming calls and answers those an answer rule takes (MCP Agent, sending not
/// stopped, a model set): after the rule's seconds of ringing, if no one took it meanwhile.
pub fn watch(core: Arc<Core>, calls: Arc<crate::calls::Calls>) {
    std::thread::Builder::new()
        .name("answer rules".into())
        .spawn(move || {
            let mut handled: HashSet<String> = HashSet::new();
            let mut seen = core.calls.head();
            loop {
                seen = core.calls.wait_after(seen, Duration::from_secs(30));
                for c in core.calls.all() {
                    let Some(id) = c["id"].as_str().map(str::to_string) else { continue };
                    if c["state"] != "ringing" || c["outgoing"] == true || handled.contains(&id) {
                        continue;
                    }
                    let s = Settings::load(&core.dir);
                    let Some(rule) = s.rule_for(&c, crate::text::now_ms()).cloned() else { continue };
                    handled.insert(id.clone());
                    if core.engine.mcp_tier() < omnicore::McpTier::Agent || crate::guard::paused(&core.dir).is_some() || crate::agent::model_ready(&core).is_err() {
                        log::info!("answer rule {:?} not used: needs MCP Agent, sending not stopped, and a model set", rule.name);
                        continue;
                    }
                    let (core, calls) = (core.clone(), calls.clone());
                    let defaults = s.defaults.clone();
                    let _ = std::thread::Builder::new().name("answer rule".into()).spawn(move || answer(core, calls, id, rule, defaults));
                }
                forget_done(&mut handled, &core.calls.all());
            }
        })
        .expect("answer rules thread");
}

/// Forgets the calls that no longer ring: an Instagram call goes by its chat's room, the same ID
/// for every call of that person, whose next calls must be answered too.
fn forget_done(handled: &mut HashSet<String>, calls: &[Value]) {
    handled.retain(|h| calls.iter().any(|c| c["id"] == h.as_str() && c["state"] == "ringing"));
}

fn answer(core: Arc<Core>, calls: Arc<crate::calls::Calls>, id: String, rule: AnswerRule, defaults: Profile) {
    std::thread::sleep(Duration::from_secs(rule.after_seconds.unwrap_or(10).min(60)));
    // Taken, declined or ended meanwhile: left alone.
    let Some(call) = core.calls.get(&id).filter(|c| c["state"] == "ringing") else { return };
    // Checked again just before taking it: sending stopped, the rule switched off or changed,
    // the plan or the model gone while it rang: not answered.
    if core.engine.mcp_tier() < omnicore::McpTier::Agent || crate::guard::paused(&core.dir).is_some() || crate::agent::model_ready(&core).is_err() {
        log::info!("answer rule {:?} not used: changed while the call rang", rule.name);
        return;
    }
    if !still_answers(&Settings::load(&core.dir), &call, &rule, crate::text::now_ms()) {
        log::info!("answer rule {:?} not used: switched off or changed while the call rang", rule.name);
        return;
    }
    let profile = rule.agent.over(&defaults);
    if let Err(e) = core.engine.answer_call(id.clone()) {
        log::warn!("answer rule {:?}: {e}", rule.name);
        return;
    }
    calls.attach_trial(core.clone(), &id, profile.record.unwrap_or(false), None);
    let out = crate::agent::start(core.clone(), calls, id.clone(), rule.goal.clone(), profile, true);
    let note = json!({ "rule": rule.name, "call_id": id, "answered": true, "agent": out.as_ref().map(|_| "started").map_err(|e| e.clone()) });
    log::info!("answer rule: {note}");
}

/// Whether the settings as they are now still answer this call with this very rule (the same
/// name and settings): one switched off, removed or changed meanwhile doesn't.
fn still_answers(now: &Settings, call: &Value, rule: &AnswerRule, now_ms: i64) -> bool {
    now.rule_for(call, now_ms).is_some_and(|r| serde_json::to_value(r).ok() == serde_json::to_value(rule).ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rule_switched_off_while_it_rings_does_not_answer() {
        let rule = AnswerRule { name: "all".into(), on: true, goal: "x".into(), ..Default::default() };
        let call = json!({ "network": "whatsapp", "name": "Bob" });
        let s = |r: AnswerRule| Settings { answer_rules: vec![r], ..Default::default() };
        assert!(still_answers(&s(rule.clone()), &call, &rule, 0));
        assert!(!still_answers(&s(AnswerRule { on: false, ..rule.clone() }), &call, &rule, 0), "switched off");
        assert!(!still_answers(&s(AnswerRule { goal: "other".into(), ..rule.clone() }), &call, &rule, 0), "changed");
        assert!(!still_answers(&Settings::default(), &call, &rule, 0), "removed");
    }

    #[test]
    fn the_next_call_of_the_same_person_is_answered_too() {
        let call = |state: &str| [json!({ "id": "ig:ROOM:1", "state": state })];
        let mut handled = HashSet::from(["ig:ROOM:1".to_string()]);
        forget_done(&mut handled, &call("ringing"));
        assert!(handled.contains("ig:ROOM:1"), "still the same ring");
        forget_done(&mut handled, &call("ended"));
        assert!(handled.is_empty());
    }

    #[test]
    fn a_call_overrides_the_defaults_and_rules_pick_calls() {
        let d = Profile { greeting_audio: Some("/x.wav".into()), instructions: Some("Be brief".into()), max_turns: Some(10), ..Default::default() };
        let call = Profile { max_turns: Some(50), ..Default::default() };
        let p = call.over(&d);
        assert_eq!(p.max_turns, Some(50));
        assert_eq!(p.instructions.as_deref(), Some("Be brief"));
        assert_eq!(p.greeting(true), Some(PathBuf::from("/x.wav")));
        assert_eq!(p.greeting(false), None, "calls placed: only when asked");
        assert_eq!(Profile { greeting_audio: Some("none".into()), ..Default::default() }.over(&d).greeting(true), None);
        let s = Settings {
            defaults: Profile::default(),
            answer_rules: vec![
                AnswerRule { name: "boss".into(), on: true, callers: vec!["Alice".into()], goal: "x".into(), ..Default::default() },
                AnswerRule { name: "all".into(), on: true, networks: vec!["whatsapp".into()], except: vec!["mum".into()], goal: "y".into(), ..Default::default() },
            ],
        };
        assert_eq!(s.rule_for(&json!({ "network": "telegram", "name": "alice B" }), 0).map(|r| r.name.as_str()), Some("boss"));
        assert_eq!(s.rule_for(&json!({ "network": "whatsapp", "name": "Bob" }), 0).map(|r| r.name.as_str()), Some("all"));
        assert!(s.rule_for(&json!({ "network": "whatsapp", "name": "Mum" }), 0).is_none());
        assert!(s.rule_for(&json!({ "network": "telegram", "name": "Bob" }), 0).is_none());
        assert!(s.check().is_ok());
        let bad = Settings { answer_rules: vec![AnswerRule { name: "a".into(), goal: " ".into(), ..Default::default() }], ..Default::default() };
        assert!(bad.check().is_err());
        assert!(Profile { system_prompt: Some("no goal here".into()), ..Default::default() }.check().is_err());
    }
}
