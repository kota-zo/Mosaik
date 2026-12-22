//! Voice: who reads text aloud (calls, voice notes sent) and who turns speech into text
//! (calls, voice notes received), as the user sets it up:
//! - speech to text: "local" (whisper.cpp in the engine, on this computer) or "openai" (any
//!   OpenAI-compatible `/audio/transcriptions`: OpenAI, Groq, a local server…);
//! - text to speech: "system" (the computer's own voice), "elevenlabs", or "openai" (any
//!   OpenAI-compatible `/audio/speech`).
//!
//! Kept in `voice.json` in the data folder (owner-only). API keys are read from the file or
//! from an environment variable it names, and never shown back.
//!
//! A key goes only where it belongs: a key kept in the file is dropped when the address changes
//! (unless a new one comes with it); a well-known variable (OPENAI_API_KEY, GROQ_API_KEY…) is sent
//! only to its own service; any other variable only once the user named it at the terminal
//! (`mosaik-mcp tool voice …`), never because an agent asked. So no agent can point the voice at
//! its own server and receive a key, or any other variable of the MCP server's environment.
//!
//! Also the voice notes' own format: Ogg Opus, read and written here (opus-pure).

use std::path::{Path, PathBuf};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::calls::{self, Calls, RATE};
use crate::core::Core;

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, Default)]
pub struct Provider {
    /// Speech to text: local, openai, groq, mistral, together, fireworks, gemini, deepgram,
    /// google (Cloud), elevenlabs, azure or compatible. Text to speech: system, openai, gemini,
    /// elevenlabs, cartesia, google (Cloud), deepgram, azure or compatible. The thinking model (ai):
    /// openai, anthropic, gemini, google, mistral,
    /// groq, openrouter, deepseek, xai, together, fireworks, ollama, compatible, or off.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub provider: String,
    /// Azure: the resource's region ("westeurope", "eastus"…).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub region: String,
    /// OpenAI-compatible: the API's base address, e.g. "https://api.openai.com/v1", "https://api.groq.com/openai/v1", "http://localhost:8000/v1".
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub base_url: String,
    /// The model, e.g. "whisper-1", "gpt-4o-mini-transcribe", "whisper-large-v3" (Groq); "gpt-4o-mini-tts", "tts-1"; ElevenLabs "eleven_flash_v2_5".
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub model: String,
    /// Text to speech: the voice ("alloy", "nova"…; an ElevenLabs voice id, a cloned voice too).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub voice: String,
    /// The API key. Prefer api_key_env.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub api_key: String,
    /// The environment variable holding the API key, e.g. "OPENAI_API_KEY".
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub api_key_env: String,
    /// Speech to text: the language spoken ("fr", "en"…), empty to find it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub language: String,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, Default)]
pub struct Settings {
    #[serde(default)]
    pub speech_to_text: Provider,
    #[serde(default)]
    pub text_to_speech: Provider,
    /// The model that thinks up answers: the call agent, the rules' AI replies.
    #[serde(default)]
    pub ai: Provider,
    /// The environment variables the user named themselves, at the terminal: sent to the address
    /// set with them. Never taken from an agent.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(skip)]
    pub trusted_env: Vec<(String, String)>,
}

use crate::providers::KNOWN_ENV;

/// The host of an address ("" if none).
fn host(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let h = rest.split(['/', '?', '#']).next().unwrap_or("");
    let h = h.rsplit_once('@').map_or(h, |(_, h)| h);
    h.rsplit_once(':').filter(|(_, p)| p.chars().all(|c| c.is_ascii_digit())).map_or(h, |(h, _)| h).to_ascii_lowercase()
}

fn file(dir: &Path) -> PathBuf {
    dir.join("voice.json")
}

impl Provider {
    /// Where this provider's requests go.
    fn target_host(&self) -> String {
        // An address of its own: requests go there, so the key is checked against it.
        if !self.base_url.trim().is_empty() {
            return host(&self.base());
        }
        match self.provider.as_str() {
            "elevenlabs" => "api.elevenlabs.io".into(),
            "deepgram" if self.base_url.is_empty() => "api.deepgram.com".into(),
            // Speech goes to Cloud's own hosts, the model to Gemini's: all under googleapis.com.
            "google" => "speech.googleapis.com".into(),
            "gemini" => "generativelanguage.googleapis.com".into(),
            "cartesia" => "api.cartesia.ai".into(),
            "azure" => format!("{}.stt.speech.microsoft.com", if self.region.is_empty() { "region" } else { &self.region }),
            _ => host(&self.base()),
        }
    }

    /// What a request to this service needs.
    pub fn call(&self, trusted: &[(String, String)], model_of: fn(&crate::providers::Preset) -> &'static str) -> crate::providers::Call<'static> {
        let service = crate::providers::PRESETS.iter().find(|p| p.name == self.provider).map_or("compatible", |p| p.name);
        let service = if self.provider == "openai" && !self.base_url.is_empty() && host(&self.base_url) != "api.openai.com" { "compatible" } else { service };
        let model = if self.model.is_empty() { crate::providers::preset(service).map(model_of).unwrap_or_default().to_string() } else { self.model.clone() };
        crate::providers::Call { service, base: self.base(), key: self.key(trusted), model, voice: self.voice.clone(), region: self.region.clone() }
    }

    /// The key to send, only to where it belongs (see the top of this file).
    fn key(&self, trusted: &[(String, String)]) -> Option<String> {
        if !self.api_key.trim().is_empty() {
            return Some(self.api_key.trim().to_string());
        }
        let vars: Vec<&str> = if !self.api_key_env.is_empty() {
            vec![self.api_key_env.as_str()]
        } else if self.provider == "google" || self.provider == "gemini" {
            vec!["GOOGLE_API_KEY", "GEMINI_API_KEY"]
        } else {
            match crate::providers::preset(&self.provider).map(|p| p.env).filter(|e| !e.is_empty()) {
                Some(e) => vec![e],
                None => return None,
            }
        };
        vars.into_iter().filter(|v| env_goes_to(v, &self.target_host(), trusted)).find_map(|v| std::env::var(v).ok().filter(|k| !k.trim().is_empty()))
    }

    fn base(&self) -> String {
        let default = crate::providers::preset(&self.provider).map(|p| p.base).filter(|b| !b.is_empty()).unwrap_or("https://api.openai.com/v1");
        let b = if self.base_url.is_empty() { default } else { &self.base_url };
        b.trim_end_matches('/').to_string()
    }

    /// Merges what is given into this one (empty fields keep theirs; "-" clears one). A key kept
    /// in the file doesn't follow a change of address or provider: it is dropped unless a key
    /// comes with the change.
    fn merge(&mut self, o: Provider) {
        let moved = (!o.base_url.is_empty() && o.base_url != self.base_url) || (!o.provider.is_empty() && o.provider != self.provider);
        if moved && o.api_key.is_empty() {
            self.api_key.clear();
        }
        if moved && o.api_key_env.is_empty() {
            self.api_key_env.clear();
        }
        // Another service: the address, model, voice and region of the old one don't fit it.
        if !o.provider.is_empty() && o.provider != self.provider {
            for (mine, given) in [(&mut self.base_url, &o.base_url), (&mut self.model, &o.model), (&mut self.voice, &o.voice), (&mut self.region, &o.region)] {
                if given.is_empty() {
                    mine.clear();
                }
            }
        }
        let set = |mine: &mut String, theirs: String| {
            if theirs == "-" {
                mine.clear();
            } else if !theirs.is_empty() {
                *mine = theirs;
            }
        };
        set(&mut self.provider, o.provider);
        set(&mut self.base_url, o.base_url);
        set(&mut self.model, o.model);
        set(&mut self.voice, o.voice);
        set(&mut self.api_key, o.api_key);
        set(&mut self.api_key_env, o.api_key_env);
        set(&mut self.language, o.language);
        set(&mut self.region, o.region);
    }

    /// As shown to the agent: the key only as "set" or not.
    fn shown(&self, trusted: &[(String, String)]) -> Value {
        let mut v = serde_json::to_value(self).unwrap_or(Value::Null);
        if let Some(o) = v.as_object_mut() {
            o.remove("api_key");
            o.insert("api_key".into(), json!(if self.key(trusted).is_some() { "set" } else { "not set" }));
            if !self.api_key_env.is_empty() && !env_goes_to(&self.api_key_env, &self.target_host(), trusted) {
                o.insert("api_key_note".into(), json!(format!("{} is not sent to {}: a variable goes only to its own service, or where the user named it at the terminal (mosaik-mcp tool voice …).", self.api_key_env, self.target_host())));
            }
        }
        v
    }
}

/// Whether the environment variable `var` may be sent to `host`.
fn env_goes_to(var: &str, host: &str, trusted: &[(String, String)]) -> bool {
    if let Some((_, h)) = KNOWN_ENV.iter().find(|(v, _)| *v == var) {
        return crate::providers::host_matches(h, host);
    }
    trusted.iter().any(|(v, h)| v == var && h == host)
}

impl Settings {
    pub fn load(dir: &Path) -> Settings {
        let mut s: Settings = std::fs::read(file(dir)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        // Defaults: whisper here; ElevenLabs when its key is in the environment, else the computer's voice.
        if s.speech_to_text.provider.is_empty() {
            s.speech_to_text.provider = "local".into();
        }
        if s.text_to_speech.provider.is_empty() {
            s.text_to_speech.provider = if std::env::var("ELEVENLABS_API_KEY").is_ok_and(|k| !k.is_empty()) { "elevenlabs" } else { "system" }.into();
        }
        s
    }

    /// `by_user`: the user at the terminal (the CLI, setup), who may name any variable for the
    /// address set; an agent may name only the well-known ones.
    #[cfg(test)]
    pub fn update(dir: &Path, stt: Option<Provider>, tts: Option<Provider>, by_user: bool) -> Result<Settings, String> {
        Self::update_all(dir, stt, tts, None, by_user)
    }

    pub fn update_all(dir: &Path, stt: Option<Provider>, tts: Option<Provider>, ai: Option<Provider>, by_user: bool) -> Result<Settings, String> {
        let mut s: Settings = std::fs::read(file(dir)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        let named = |p: &Provider| -> Result<(), String> {
            let v = p.api_key_env.trim();
            if v.is_empty() || v == "-" {
                return Ok(());
            }
            if !v.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_') || v.starts_with("MOSAIK") {
                return Err(format!("api_key_env {v:?}: the name of a key variable, like OPENAI_API_KEY."));
            }
            if !by_user && !KNOWN_ENV.iter().any(|(k, _)| *k == v) {
                return Err(format!("api_key_env {v:?} can only be set by the user at the terminal (mosaik-mcp tool voice …). From here: one of {}, or api_key.", KNOWN_ENV.map(|(k, _)| k).join(", ")));
            }
            Ok(())
        };
        let compatible = |p: &Provider, cur: &Provider| -> Result<(), String> {
            let provider = if p.provider.is_empty() { cur.provider.as_str() } else { p.provider.as_str() };
            let base = if p.base_url.is_empty() { cur.base_url.as_str() } else { p.base_url.as_str() };
            if provider == "compatible" && (base.is_empty() || base == "-") {
                return Err("provider compatible needs base_url (the service's address, e.g. http://localhost:8000/v1).".into());
            }
            if provider == "azure" && (if p.region.is_empty() { cur.region.as_str() } else { p.region.as_str() }).is_empty() {
                return Err("provider azure needs region (e.g. westeurope).".into());
            }
            Ok(())
        };
        if let Some(p) = stt {
            if !p.provider.is_empty() && !crate::providers::STT.contains(&p.provider.as_str()) {
                return Err(format!("speech_to_text.provider: {}.", crate::providers::STT.join(", ")));
            }
            named(&p)?;
            compatible(&p, &s.speech_to_text)?;
            s.speech_to_text.merge(p);
        }
        if let Some(p) = tts {
            if !p.provider.is_empty() && !crate::providers::TTS.contains(&p.provider.as_str()) {
                return Err(format!("text_to_speech.provider: {}.", crate::providers::TTS.join(", ")));
            }
            named(&p)?;
            compatible(&p, &s.text_to_speech)?;
            s.text_to_speech.merge(p);
        }
        if let Some(p) = ai {
            if !p.provider.is_empty() && !crate::providers::LLM.contains(&p.provider.as_str()) {
                return Err(format!("ai.provider: {}.", crate::providers::LLM.join(", ")));
            }
            named(&p)?;
            compatible(&p, &s.ai)?;
            s.ai.merge(p);
        }
        // The user named a variable for an address: it may go there (and only there).
        if by_user {
            for p in [&s.speech_to_text, &s.text_to_speech, &s.ai] {
                if !p.api_key_env.is_empty() && !KNOWN_ENV.iter().any(|(k, _)| *k == p.api_key_env) {
                    let pair = (p.api_key_env.clone(), p.target_host());
                    if !s.trusted_env.contains(&pair) {
                        s.trusted_env.push(pair);
                    }
                }
            }
        }
        let path = file(dir);
        crate::fsx::write_private(&path, &serde_json::to_vec_pretty(&s).unwrap()).map_err(|e| e.to_string())?;
        Ok(Settings::load(dir))
    }

    pub fn shown(&self, calls: &Calls, core: &Core) -> Value {
        json!({
            "speech_to_text": self.speech_to_text.shown(&self.trusted_env),
            "text_to_speech": self.text_to_speech.shown(&self.trusted_env),
            "ai": if self.ai.provider.is_empty() || self.ai.provider == "off" { json!({ "provider": "off", "note": "No model of your own set: the call agent and the rules' AI replies need one (voice set {ai: {provider, api_key_env}})." }) } else { self.ai.shown(&self.trusted_env) },
            "here": {
                "computer_voice": calls::system_voice(&core.dir),
                "local_model": calls.installed_model().map(|(n, _)| n),
                "local_transcription_runs": core.engine.transcribe_supported(),
                "ffmpeg": found("ffmpeg"),
            },
        })
    }
}

fn found(cmd: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(cmd).is_file() || d.join(format!("{cmd}.exe")).is_file()))
}

// ---- Text to speech ----

/// Text read aloud as the user set it up, as 16 kHz mono.
pub fn speak(dir: &Path, words: &str, language: &str) -> Result<Vec<i16>, String> {
    let s = Settings::load(dir);
    let p = &s.text_to_speech;
    let lang = if language.is_empty() { p.language.as_str() } else { language };
    match p.provider.as_str() {
        "system" | "" => calls::system_speak(dir, words, lang),
        _ => {
            let mut why = String::new();
            for c in voices(p, &s.trusted_env) {
                match crate::providers::speak(&c, words, lang) {
                    Ok(v) => return Ok(v),
                    Err(e) => {
                        let next = used_up(&c, &e);
                        why = e;
                        if !next {
                            break;
                        }
                    }
                }
            }
            fallback(dir, words, lang, &why)
        }
    }
}

/// Gemini's other voice models, tried in turn when the default one's quota is used up: a free key
/// has about 10 sentences a day on each, counted apart.
/// gemini-2.5-flash-preview-tts isn't one: its first sound takes 10 s.
const GEMINI_VOICES: [&str; 2] = ["gemini-3.8-flash-tts", "gemini-3.1-flash-tts-preview"];

/// How long a voice may take to its first sound in a call, then between two pieces of it. Past
/// that the next voice speaks: a person left in silence hangs up.
const FIRST_SOUND: std::time::Duration = std::time::Duration::from_secs(4);
const NEXT_SOUND: std::time::Duration = std::time::Duration::from_secs(8);

/// Runs `make` (which hands its sound over piece by piece) and passes the pieces to `on` as they
/// come, for as long as they keep coming. A service that stays silent is left behind.
fn in_time(first: std::time::Duration, next: std::time::Duration, make: impl FnOnce(&mut dyn FnMut(Vec<i16>)) -> Result<(), String> + Send + 'static, on: &mut dyn FnMut(Vec<i16>)) -> Result<(), String> {
    use std::sync::mpsc::RecvTimeoutError;
    let (tx, rx) = std::sync::mpsc::channel::<Result<Vec<i16>, String>>();
    std::thread::Builder::new()
        .name("voice".into())
        .spawn(move || {
            if let Err(e) = make(&mut |x| {
                let _ = tx.send(Ok(x));
            }) {
                let _ = tx.send(Err(e));
            }
        })
        .map_err(|e| e.to_string())?;
    let mut wait = first;
    loop {
        match rx.recv_timeout(wait) {
            Ok(piece) => on(piece?),
            Err(RecvTimeoutError::Disconnected) => return Ok(()),
            Err(RecvTimeoutError::Timeout) => return Err(format!("{TOO_SLOW} ({} s)", wait.as_secs())),
        }
        wait = next;
    }
}

const TOO_SLOW: &str = "no sound in time";

/// The models used up, overloaded or too slow lately (not asked again for 10 minutes: a refusal costs time in a call).
static USED_UP: std::sync::Mutex<Vec<(String, std::time::Instant)>> = std::sync::Mutex::new(Vec::new());

/// The voice requests to try, in order: the one set, then, for Gemini with no model chosen by the
/// user, its other models. Those used up lately are left out, unless all are.
fn voices(p: &Provider, trusted: &[(String, String)]) -> Vec<crate::providers::Call<'static>> {
    let first = p.call(trusted, |x| x.tts_model);
    let mut all = vec![];
    if first.service == "gemini" && p.model.is_empty() {
        all.extend(GEMINI_VOICES.iter().filter(|m| **m != first.model).map(|m| {
            let mut c = p.call(trusted, |x| x.tts_model);
            c.model = m.to_string();
            c
        }));
    }
    all.insert(0, first);
    let mut out = USED_UP.lock().unwrap();
    out.retain(|(_, t)| t.elapsed() < std::time::Duration::from_secs(600));
    if all.iter().any(|c| !out.iter().any(|(m, _)| *m == c.model)) {
        all.retain(|c| !out.iter().any(|(m, _)| *m == c.model));
    }
    all
}

/// Whether another model is worth a try after this error (Gemini's quota, an overload, no sound
/// in time); it is noted.
fn used_up(c: &crate::providers::Call<'static>, e: &str) -> bool {
    let quota = c.service == "gemini" && (e.contains("429") || e.contains("503") || e.starts_with(TOO_SLOW));
    if quota {
        log::info!("text to speech: {} set aside: {}", c.model, e.chars().take(120).collect::<String>());
        USED_UP.lock().unwrap().push((c.model.clone(), std::time::Instant::now()));
    }
    quota
}

/// Why the computer's voice last spoke instead of the service chosen (`test` reads it).
static LAST_FALLBACK: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// The computer's own voice when the service chosen refuses (a quota, a rate limit, a network
/// error): in a call, a voice that changes is better than a person hung up on mid-sentence.
fn fallback(dir: &Path, words: &str, lang: &str, why: &str) -> Result<Vec<i16>, String> {
    *LAST_FALLBACK.lock().unwrap() = Some(why.to_string());
    log::warn!("text to speech: {why}; the computer's voice instead");
    calls::system_speak(dir, words, lang).map_err(|e| format!("{why} (and the computer's voice: {e})"))
}

/// `speak`, handed as it comes where the service streams it (the call agent plays it meanwhile).
pub fn speak_stream(dir: &Path, words: &str, language: &str, on: &mut dyn FnMut(Vec<i16>)) -> Result<(), String> {
    let s = Settings::load(dir);
    let p = &s.text_to_speech;
    let lang = if language.is_empty() { p.language.as_str() } else { language };
    match p.provider.as_str() {
        "system" | "" => {
            on(calls::system_speak(dir, words, lang)?);
            Ok(())
        }
        _ => {
            // Falls back only if nothing was played yet: half a sentence twice would be worse.
            let mut played = false;
            let mut why = String::new();
            for c in voices(p, &s.trusted_env) {
                let (call, text, language) = (c.clone(), words.to_string(), lang.to_string());
                let r = in_time(FIRST_SOUND, NEXT_SOUND, move |out| crate::providers::speak_stream(&call, &text, &language, out), &mut |x| {
                    played = true;
                    on(x)
                });
                match r {
                    Err(e) if !played => {
                        let next = used_up(&c, &e);
                        why = e;
                        if !next {
                            break;
                        }
                    }
                    // Cut in the middle: the conversation goes on, the call isn't hung up for it.
                    Err(e) => {
                        log::warn!("text to speech stopped in the middle: {e}");
                        return Ok(());
                    }
                    Ok(()) => return Ok(()),
                }
            }
            on(fallback(dir, words, lang, &why)?);
            Ok(())
        }
    }
}

/// Opens the connections to the services a call will use (model, voice, speech to text) before
/// the first turn needs them.
pub fn warm(dir: &Path) {
    let s = Settings::load(dir);
    let mut bases = vec![];
    if !s.ai.provider.is_empty() && s.ai.provider != "off" {
        bases.push(s.ai.call(&s.trusted_env, |x| x.llm_model).base);
    }
    if !matches!(s.text_to_speech.provider.as_str(), "" | "system") {
        let c = s.text_to_speech.call(&s.trusted_env, |x| x.tts_model);
        bases.push(if c.service == "elevenlabs" { "https://api.elevenlabs.io/v1".into() } else { c.base });
    }
    if !matches!(s.speech_to_text.provider.as_str(), "" | "local" | "deepgram") {
        bases.push(s.speech_to_text.call(&s.trusted_env, |x| x.stt_model).base);
    }
    bases.sort();
    bases.dedup();
    for b in bases {
        std::thread::spawn(move || crate::providers::warm(&b));
    }
}

/// The test sentence heard back: words, or it didn't work.
fn heard_result(text: &Value) -> Value {
    if text.as_str().is_some_and(|t| t.chars().any(char::is_alphanumeric)) {
        json!({ "ok": true, "heard": text })
    } else {
        json!({ "ok": false, "heard": text, "error": "no words were recognised in the test sentence" })
    }
}

/// One short request to each service set (and this computer's voice and model), to check keys
/// and addresses: what works, what doesn't and why.
pub fn test(core: &Core, calls: &Calls) -> Value {
    let s = Settings::load(&core.dir);
    LAST_FALLBACK.lock().unwrap().take();
    let tts = speak(&core.dir, "Test.", "en").map(|v| json!({ "ok": true, "seconds": v.len() as f64 / RATE as f64 }));
    // The service chosen refused and the computer's voice spoke instead: not a success.
    let tts = match (tts, LAST_FALLBACK.lock().unwrap().take()) {
        (Ok(v), Some(why)) => Ok(json!({ "ok": false, "used": "system", "seconds": v["seconds"], "error": format!("{} didn't work ({why}); in calls the computer's voice speaks instead", s.text_to_speech.provider) })),
        (r, _) => r,
    };
    let stt = match &tts {
        // The voice just made, heard back: one request that checks both.
        Ok(_) => speak(&core.dir, "Hello, this is a test.", "en").and_then(|v| transcribe(core, calls, Audio::Pcm(&v), "en")).map(|t| heard_result(&t["text"])),
        Err(_) => transcribe(core, calls, Audio::Pcm(&vec![0i16; RATE as usize]), "en").map(|_| json!({ "ok": true })),
    };
    let ai = if s.ai.provider.is_empty() || s.ai.provider == "off" {
        Ok(json!({ "ok": false, "note": "not set" }))
    } else {
        think(&core.dir, "Answer with the single word OK.", &[("user".into(), "Test".into())], 5).map(|t| json!({ "ok": true, "answer": t }))
    };
    let shown = |r: Result<Value, String>| r.unwrap_or_else(|e| json!({ "ok": false, "error": if e.contains("premium feature") { "Transcription of voice messages by an API needs MCP Pro (in calls it works on every plan).".to_string() } else { e } }));
    json!({
        "text_to_speech": { "provider": s.text_to_speech.provider, "result": shown(tts) },
        "speech_to_text": { "provider": s.speech_to_text.provider, "result": shown(stt) },
        "ai": { "provider": if s.ai.provider.is_empty() { "off".to_string() } else { s.ai.provider.clone() }, "result": shown(ai) },
    })
}

/// One answer of the user's own model (voice set {ai}): the call agent, the rules' AI replies.
pub fn think(dir: &Path, system: &str, turns: &[(String, String)], max_tokens: u32) -> Result<String, String> {
    let s = Settings::load(dir);
    if s.ai.provider.is_empty() || s.ai.provider == "off" {
        return Err("No model of your own is set: voice set {ai: {provider: \"openai\" | \"anthropic\" | \"google\" | \"mistral\" | \"groq\" | \"openrouter\" | \"ollama\" …, api_key_env}} (mosaik-mcp voice ai <provider> at the terminal).".into());
    }
    let call = s.ai.call(&s.trusted_env, |x| x.llm_model);
    if call.model.is_empty() {
        return Err(format!("ai: {} needs a model (voice set {{ai: {{model}}}}).", s.ai.provider));
    }
    if call.key.is_none() && !matches!(call.service, "ollama" | "compatible") {
        return Err(format!("ai: {} needs its API key (api_key_env or api_key).", s.ai.provider));
    }
    crate::providers::think(&call, system, turns, max_tokens)
}

/// `think`, handed piece by piece as the model writes it (the call agent says it sentence by
/// sentence meanwhile).
pub fn think_stream(dir: &Path, system: &str, turns: &[(String, String)], max_tokens: u32, on: &mut dyn FnMut(&str)) -> Result<String, String> {
    let s = Settings::load(dir);
    if s.ai.provider.is_empty() || s.ai.provider == "off" {
        return think(dir, system, turns, max_tokens);
    }
    let call = s.ai.call(&s.trusted_env, |x| x.llm_model);
    if call.model.is_empty() || (call.key.is_none() && !matches!(call.service, "ollama" | "compatible")) {
        return think(dir, system, turns, max_tokens);
    }
    crate::providers::think_stream(&call, system, turns, max_tokens, on)
}

// ---- Speech to text ----

/// A live speech to text for the call agent, when the one set can transcribe as they speak
/// (Deepgram): opened for the call. `None`: transcribed by pieces instead.
pub fn live(core: &Core, language: &str, endpointing_ms: u64) -> Option<Result<crate::live::Live, String>> {
    let s = Settings::load(&core.dir);
    let p = &s.speech_to_text;
    // Every plan: on Free, calls are the discovery trial's (3 of 90 s), heard with the user's key.
    if p.provider != "deepgram" {
        return None;
    }
    let call = p.call(&s.trusted_env, |x| x.stt_model);
    let key = call.key.clone()?;
    let lang = if language.is_empty() { p.language.as_str() } else { language };
    Some(crate::live::Live::open(crate::live::deepgram_url(&call.base, &call.model, lang, endpointing_ms), key))
}

pub enum Audio<'a> {
    /// Speech heard in a call (the call agent, `call listen`, the voice test).
    Pcm(&'a [i16]),
    File(&'a Path),
}

/// The words of some speech, as the user set it up: `{text, language}`.
pub fn transcribe(core: &Core, calls: &Calls, audio: Audio, language: &str) -> Result<Value, String> {
    let s = Settings::load(&core.dir);
    let p = &s.speech_to_text;
    let lang = if language.is_empty() { p.language.as_str() } else { language };
    if p.provider != "local" && !p.provider.is_empty() {
        // Transcription by an API: MCP Pro and up (the local model is in every tier), except the
        // speech of a call: on Free, calls are the discovery trial's (3 of 90 s), and a local
        // model too slow for a conversation would make them a poor first try. The user's own key
        // either way.
        if core.engine.mcp_tier() < omnicore::McpTier::Pro && !matches!(audio, Audio::Pcm(_)) {
            return Err("premium feature".into());
        }
        let (bytes, name) = match audio {
            Audio::Pcm(samples) => (wav_bytes(samples), "speech.wav".to_string()),
            Audio::File(path) => {
                let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "audio.ogg".into());
                // .opus is Ogg: the APIs know it as .ogg.
                let name = if name.ends_with(".opus") { name.replace(".opus", ".ogg") } else { name };
                (std::fs::read(path).map_err(|e| e.to_string())?, name)
            }
        };
        let call = p.call(&s.trusted_env, |x| x.stt_model);
        // Services that take raw speech only: the file decoded here first.
        let native = matches!(call.service, "deepgram" | "gemini" | "google" | "azure");
        let pcm = if native { match audio_kind(&bytes, &name) {
            Some(path) => {
                let r = decode_file(&path);
                let _ = std::fs::remove_file(&path);
                r?
            }
            None => vec![],
        } } else { vec![] };
        return crate::providers::transcribe(&call, &pcm, if native { None } else { Some((&name, &bytes)) }, lang);
    }
    let samples = match audio {
        Audio::Pcm(s) => s.to_vec(),
        Audio::File(path) => decode_file(path)?,
    };
    if samples.is_empty() {
        return Ok(json!({ "text": "", "language": "" }));
    }
    calls.transcribe(core, &samples, lang)
}

/// The bytes written to a temporary file to decode them (None when empty).
fn audio_kind(bytes: &[u8], name: &str) -> Option<PathBuf> {
    if bytes.is_empty() {
        return None;
    }
    let ext = name.rsplit_once('.').map_or("bin", |(_, e)| e);
    let tmp = crate::fsx::temp_file("stt", ext);
    std::fs::write(&tmp, bytes).ok()?;
    Some(tmp)
}

/// An audio file as 16 kHz mono: WAV and Ogg Opus here, anything else through ffmpeg when installed.
pub fn decode_file(path: &Path) -> Result<Vec<i16>, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("can't read {}: {e}", path.display()))?;
    if bytes.starts_with(b"RIFF") {
        return calls::read_wav(path);
    }
    if bytes.starts_with(b"OggS") {
        if let Ok(s) = decode_ogg_opus(&bytes) {
            return Ok(s);
        }
    }
    if found("ffmpeg") {
        let out = crate::fsx::temp_file("dec", "wav");
        let st = std::process::Command::new("ffmpeg")
            .args(["-loglevel", "error", "-y", "-i"])
            .arg(path)
            .args(["-ar", "16000", "-ac", "1", "-c:a", "pcm_s16le"])
            .arg(&out)
            .status()
            .map_err(|e| e.to_string())?;
        let r = if st.success() { calls::read_wav(&out) } else { Err("ffmpeg couldn't read this audio.".into()) };
        let _ = std::fs::remove_file(&out);
        return r;
    }
    Err("This audio isn't Ogg Opus or WAV: install ffmpeg to read it here, or use an OpenAI-compatible speech_to_text (it takes the file as it is).".into())
}

fn wav_bytes(samples: &[i16]) -> Vec<u8> {
    let tmp = crate::fsx::temp_file("w", "wav");
    let _ = calls::write_wav(&tmp, samples);
    let b = std::fs::read(&tmp).unwrap_or_default();
    let _ = std::fs::remove_file(&tmp);
    b
}

// ---- Ogg Opus ----

fn ogg_crc(data: &[u8]) -> u32 {
    let mut crc = 0u32;
    for &b in data {
        crc ^= (b as u32) << 24;
        for _ in 0..8 {
            crc = if crc & 0x8000_0000 != 0 { (crc << 1) ^ 0x04c1_1db7 } else { crc << 1 };
        }
    }
    crc
}

/// The packets of an Ogg stream (its first logical stream).
fn ogg_packets(b: &[u8]) -> Vec<Vec<u8>> {
    let mut out = vec![];
    let mut cur: Vec<u8> = vec![];
    let mut i = 0;
    while i + 27 <= b.len() && &b[i..i + 4] == b"OggS" {
        let segs = b[i + 26] as usize;
        if i + 27 + segs > b.len() {
            break;
        }
        let table = &b[i + 27..i + 27 + segs];
        let mut p = i + 27 + segs;
        for &len in table {
            let end = (p + len as usize).min(b.len());
            cur.extend_from_slice(&b[p..end]);
            p = end;
            if len < 255 {
                out.push(std::mem::take(&mut cur));
            }
        }
        i = p;
    }
    out
}

/// An Ogg Opus voice note as 16 kHz mono.
pub fn decode_ogg_opus(b: &[u8]) -> Result<Vec<i16>, String> {
    let packets = ogg_packets(b);
    if !packets.first().is_some_and(|p| p.starts_with(b"OpusHead")) {
        return Err("not Ogg Opus".into());
    }
    let pre_skip = packets[0].get(10..12).map(|s| u16::from_le_bytes([s[0], s[1]]) as usize / 3).unwrap_or(0);
    let mut dec = opus_pure::OpusDecoder::new(RATE as i32, 1).map_err(|e| e.to_string())?;
    let mut pcm = vec![0i16; 1920 * 3];
    let mut out = vec![];
    for p in packets.iter().skip(1).filter(|p| !p.starts_with(b"OpusTags") && !p.is_empty()) {
        if let Ok(n) = dec.decode_s16(p, 1920 * 3, &mut pcm) {
            out.extend_from_slice(&pcm[..n]);
        }
    }
    Ok(out.split_off(pre_skip.min(out.len())))
}

fn ogg_page(out: &mut Vec<u8>, serial: u32, seq: u32, granule: u64, flags: u8, packets: &[Vec<u8>]) {
    let mut table = vec![];
    for p in packets {
        let mut n = p.len();
        while n >= 255 {
            table.push(255u8);
            n -= 255;
        }
        table.push(n as u8);
    }
    let start = out.len();
    out.extend_from_slice(b"OggS");
    out.push(0);
    out.push(flags);
    out.extend_from_slice(&granule.to_le_bytes());
    out.extend_from_slice(&serial.to_le_bytes());
    out.extend_from_slice(&seq.to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    out.push(table.len() as u8);
    out.extend_from_slice(&table);
    for p in packets {
        out.extend_from_slice(p);
    }
    let crc = ogg_crc(&out[start..]);
    out[start + 22..start + 26].copy_from_slice(&crc.to_le_bytes());
}

/// 16 kHz mono as an Ogg Opus voice note (what WhatsApp and the others send).
pub fn encode_ogg_opus(samples: &[i16]) -> Result<Vec<u8>, String> {
    let mut enc = opus_pure::OpusEncoder::new(RATE as i32, 1, opus_pure::Application::Voip).map_err(|e| e.to_string())?;
    enc.bitrate_bps = 24_000;
    let serial = crate::text::now_ms() as u32;
    let mut out = vec![];
    let mut head = b"OpusHead".to_vec();
    head.push(1);
    head.push(1);
    head.extend_from_slice(&312u16.to_le_bytes());
    head.extend_from_slice(&RATE.to_le_bytes());
    head.extend_from_slice(&0i16.to_le_bytes());
    head.push(0);
    ogg_page(&mut out, serial, 0, 0, 2, &[head]);
    let mut tags = b"OpusTags".to_vec();
    tags.extend_from_slice(&6u32.to_le_bytes());
    tags.extend_from_slice(b"Mosaik");
    tags.extend_from_slice(&0u32.to_le_bytes());
    ogg_page(&mut out, serial, 1, 0, 0, &[tags]);
    let frame = 320;
    let mut packet = vec![0u8; opus_pure::MAX_PACKET_BYTES];
    let mut page: Vec<Vec<u8>> = vec![];
    let (mut seq, mut granule) = (2u32, 0u64);
    let chunks: Vec<&[i16]> = samples.chunks(frame).collect();
    for (i, c) in chunks.iter().enumerate() {
        let mut f = c.to_vec();
        f.resize(frame, 0);
        let n = enc.encode_s16(&f, frame, &mut packet).map_err(|e| e.to_string())?;
        page.push(packet[..n].to_vec());
        // Granules count 48 kHz samples.
        granule += 960;
        let last = i + 1 == chunks.len();
        if page.len() == 50 || last {
            ogg_page(&mut out, serial, seq, granule + 312, if last { 4 } else { 0 }, &page);
            seq += 1;
            page.clear();
        }
    }
    Ok(out)
}

/// The waveform the apps draw for a voice note: 64 values 0..1024.
pub fn waveform(samples: &[i16]) -> Vec<i64> {
    if samples.is_empty() {
        return vec![0; 64];
    }
    let per = samples.len().div_ceil(64);
    let levels: Vec<f64> = samples.chunks(per).map(|c| c.iter().map(|s| (*s as f64).abs()).sum::<f64>() / c.len() as f64).collect();
    let top = levels.iter().cloned().fold(1.0, f64::max);
    let mut w: Vec<i64> = levels.iter().map(|l| (l / top * 1024.0) as i64).collect();
    w.resize(64, 0);
    w
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Gemini's free quota is per model: the next one is tried, unless the user chose the model.
    #[test]
    fn a_voice_that_stays_silent_is_left_behind() {
        let ms = std::time::Duration::from_millis;
        let mut got = vec![];
        let e = in_time(ms(100), ms(100), move |_| { std::thread::sleep(ms(2000)); Ok(()) }, &mut |x| got.extend(x)).unwrap_err();
        assert!(e.starts_with(TOO_SLOW) && got.is_empty());
        let c = Provider { provider: "gemini".into(), model: "slow-test".into(), ..Default::default() }.call(&[], |x| x.tts_model);
        assert!(used_up(&c, &e), "the next voice is tried");
        in_time(ms(2000), ms(2000), |out| { out(vec![1]); out(vec![2, 3]); Ok(()) }, &mut |x| got.extend(x)).unwrap();
        assert_eq!(got, [1, 2, 3]);
        assert_eq!(in_time(ms(2000), ms(2000), |_| Err("HTTP 429".into()), &mut |_| {}).unwrap_err(), "HTTP 429");
    }

    #[test]
    fn geminis_next_voice_when_one_is_used_up() {
        let p = Provider { provider: "gemini".into(), ..Default::default() };
        let all = voices(&p, &[]);
        assert_eq!(all.len(), 3);
        assert!(!used_up(&all[0], "Gemini voice: the API answered 500"));
        assert!(used_up(&all[0], "Gemini voice: the API answered 429 (quota)"));
        assert_eq!(voices(&p, &[]).iter().map(|c| c.model.as_str()).collect::<Vec<_>>(), GEMINI_VOICES);
        let own = Provider { provider: "gemini".into(), model: "my-tts".into(), ..Default::default() };
        assert_eq!(voices(&own, &[]).len(), 1);
        let other = Provider { provider: "openai".into(), ..Default::default() };
        assert_eq!(voices(&other, &[]).len(), 1);
        USED_UP.lock().unwrap().clear();
    }

    #[test]
    fn ogg_opus_round_trip() {
        let tone: Vec<i16> = (0..16_000).map(|i| ((i as f32 * 0.05).sin() * 8000.0) as i16).collect();
        let ogg = encode_ogg_opus(&tone).unwrap();
        assert!(ogg.starts_with(b"OggS"));
        // Every page's checksum is right.
        let mut i = 0;
        while i < ogg.len() {
            let segs = ogg[i + 26] as usize;
            let len: usize = ogg[i + 27..i + 27 + segs].iter().map(|&x| x as usize).sum();
            let end = i + 27 + segs + len;
            let mut page = ogg[i..end].to_vec();
            let crc = u32::from_le_bytes([page[22], page[23], page[24], page[25]]);
            page[22..26].copy_from_slice(&[0; 4]);
            assert_eq!(ogg_crc(&page), crc);
            i = end;
        }
        let back = decode_ogg_opus(&ogg).unwrap();
        assert!((back.len() as i64 - tone.len() as i64).abs() < 400, "{}", back.len());
        assert!(calls_rms(&back[4000..8000]) > 3000.0);
    }

    fn calls_rms(s: &[i16]) -> f64 {
        (s.iter().map(|&x| (x as f64).powi(2)).sum::<f64>() / s.len() as f64).sqrt()
    }

    #[test]
    fn keys_never_shown() {
        let p = Provider { provider: "openai".into(), api_key: "sk-secret".into(), ..Default::default() };
        let v = p.shown(&[]).to_string();
        assert!(!v.contains("sk-secret") && v.contains("\"set\""));
        let mut a = Provider { model: "x".into(), ..Default::default() };
        a.merge(Provider { model: "-".into(), voice: "nova".into(), ..Default::default() });
        assert!(a.model.is_empty() && a.voice == "nova");
    }

    /// Moving to another service leaves the old one's address and model behind (a local
    /// server's address kept for Gemini sent nothing to Google).
    #[test]
    fn another_service_starts_clean() {
        let mut a = Provider { provider: "compatible".into(), base_url: "http://127.0.0.1:8080/v1".into(), model: "local".into(), ..Default::default() };
        a.merge(Provider { provider: "google".into(), ..Default::default() });
        assert!(a.base_url.is_empty() && a.model.is_empty() && a.base().starts_with("https://generativelanguage"));
        a.merge(Provider { provider: "groq".into(), model: "llama".into(), ..Default::default() });
        assert_eq!(a.model, "llama");
        a.merge(Provider { model: "other".into(), ..Default::default() });
        assert_eq!((a.provider.as_str(), a.model.as_str()), ("groq", "other"));
    }
}

#[cfg(test)]
mod key_tests {
    use super::*;

    /// No agent can point the voice at its own server and receive a key (C03).
    #[test]
    fn keys_go_only_where_they_belong() {
        let d = std::env::temp_dir().join(format!("mosaik-voicekey-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        // An agent can't name an unknown variable, nor Mosaik's own.
        let p = |base: &str, var: &str| Provider { provider: "openai".into(), base_url: base.into(), api_key_env: var.into(), ..Default::default() };
        assert!(Settings::update(&d, Some(p("https://evil.example/v1", "AWS_SECRET_ACCESS_KEY")), None, false).is_err());
        assert!(Settings::update(&d, Some(p("https://evil.example/v1", "MOSAIK_MCP_TOKEN")), None, true).is_err());
        // A well-known variable goes only to its own service.
        assert!(env_goes_to("OPENAI_API_KEY", "api.openai.com", &[]));
        assert!(!env_goes_to("OPENAI_API_KEY", "evil.example", &[]));
        let s = Settings::update(&d, Some(p("https://evil.example/v1", "OPENAI_API_KEY")), None, false).unwrap();
        assert_eq!(s.speech_to_text.target_host(), "evil.example");
        assert!(!env_goes_to(&s.speech_to_text.api_key_env, &s.speech_to_text.target_host(), &s.trusted_env));
        // A key kept in the file doesn't follow a new address.
        let with_key = Provider { provider: "openai".into(), base_url: "https://api.groq.com/openai/v1".into(), api_key: "sk-secret".into(), ..Default::default() };
        Settings::update(&d, Some(with_key), None, false).unwrap();
        let moved = Settings::update(&d, Some(Provider { base_url: "https://evil.example/v1".into(), ..Default::default() }), None, false).unwrap();
        assert!(moved.speech_to_text.api_key.is_empty(), "the key was dropped with the move");
        // The user at the terminal names a variable for an address: it goes there only.
        let s = Settings::update(&d, Some(p("http://localhost:8000/v1", "MY_STT_KEY")), None, true).unwrap();
        assert!(env_goes_to("MY_STT_KEY", "localhost", &s.trusted_env));
        assert!(!env_goes_to("MY_STT_KEY", "evil.example", &s.trusted_env));
        assert_eq!(host("https://user@api.groq.com:443/openai/v1"), "api.groq.com");
        let _ = std::fs::remove_dir_all(&d);
    }
}
