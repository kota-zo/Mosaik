//! The services the user can plug in with their own API key, ready to use by their name:
//! - speech to text: OpenAI, Groq, Mistral (Voxtral), Together, Fireworks (all through the
//!   OpenAI-compatible `/audio/transcriptions`), Gemini, Deepgram, Google Cloud, ElevenLabs
//!   (Scribe), Azure;
//! - text to speech: OpenAI (and any compatible `/audio/speech`), Gemini, ElevenLabs, Cartesia,
//!   Mistral (Voxtral), Groq (Orpheus), Google Cloud, Deepgram (Aura), Azure;
//! - a model that thinks up answers (the call agent, the rules' AI replies): OpenAI, Anthropic,
//!   Google Gemini, Mistral, Groq, OpenRouter, DeepSeek, xAI, Together, Fireworks, Ollama on this
//!   computer, or any OpenAI-compatible `/chat/completions`.
//!
//! Each service has its default address, model and key variable; the user can change any of them.
//! What the services cost is between the user and them.

use std::io::Read;

use base64::Engine as _;
use serde_json::{Value, json};

/// A service known by its name.
pub struct Preset {
    pub name: &'static str,
    /// Its OpenAI-compatible base address ("" when it has its own API).
    pub base: &'static str,
    /// The environment variable that usually holds its key.
    pub env: &'static str,
    pub stt_model: &'static str,
    pub tts_model: &'static str,
    pub llm_model: &'static str,
}

pub const PRESETS: [Preset; 17] = [
    Preset { name: "openai", base: "https://api.openai.com/v1", env: "OPENAI_API_KEY", stt_model: "gpt-4o-mini-transcribe", tts_model: "gpt-4o-mini-tts", llm_model: "gpt-4.1-mini" },
    Preset { name: "groq", base: "https://api.groq.com/openai/v1", env: "GROQ_API_KEY", stt_model: "whisper-large-v3-turbo", tts_model: "canopylabs/orpheus-v1-english", llm_model: "llama-3.3-70b-versatile" },
    Preset { name: "mistral", base: "https://api.mistral.ai/v1", env: "MISTRAL_API_KEY", stt_model: "voxtral-mini-latest", tts_model: "voxtral-mini-tts-2603", llm_model: "mistral-small-latest" },
    Preset { name: "together", base: "https://api.together.xyz/v1", env: "TOGETHER_API_KEY", stt_model: "openai/whisper-large-v3", tts_model: "", llm_model: "meta-llama/Llama-3.3-70B-Instruct-Turbo" },
    Preset { name: "fireworks", base: "https://api.fireworks.ai/inference/v1", env: "FIREWORKS_API_KEY", stt_model: "whisper-v3", tts_model: "", llm_model: "accounts/fireworks/models/llama-v3p3-70b-instruct" },
    Preset { name: "openrouter", base: "https://openrouter.ai/api/v1", env: "OPENROUTER_API_KEY", stt_model: "", tts_model: "", llm_model: "openai/gpt-4.1-mini" },
    Preset { name: "deepseek", base: "https://api.deepseek.com/v1", env: "DEEPSEEK_API_KEY", stt_model: "", tts_model: "", llm_model: "deepseek-chat" },
    Preset { name: "xai", base: "https://api.x.ai/v1", env: "XAI_API_KEY", stt_model: "", tts_model: "", llm_model: "grok-3-mini" },
    Preset { name: "ollama", base: "http://127.0.0.1:11434/v1", env: "", stt_model: "", tts_model: "", llm_model: "llama3.2" },
    // Gemini answers on an OpenAI-compatible address too (chat); speech goes to Cloud's own APIs.
    Preset { name: "google", base: "https://generativelanguage.googleapis.com/v1beta/openai", env: "GOOGLE_API_KEY", stt_model: "latest_long", tts_model: "", llm_model: "gemini-3.1-flash-lite" },
    // Gemini with the key of Google AI Studio (free tier included): speech to text, voices and the
    // model, all on generativelanguage.googleapis.com.
    Preset { name: "gemini", base: "https://generativelanguage.googleapis.com/v1beta/openai", env: "GEMINI_API_KEY", stt_model: "gemini-3.1-flash-lite", tts_model: "gemini-3.8-flash-lite-tts", llm_model: "gemini-3.1-flash-lite" },
    Preset { name: "cartesia", base: "https://api.cartesia.ai", env: "CARTESIA_API_KEY", stt_model: "", tts_model: "sonic-2", llm_model: "" },
    Preset { name: "anthropic", base: "https://api.anthropic.com/v1", env: "ANTHROPIC_API_KEY", stt_model: "", tts_model: "", llm_model: "claude-haiku-5-5" },
    Preset { name: "deepgram", base: "https://api.deepgram.com/v1", env: "DEEPGRAM_API_KEY", stt_model: "nova-3", tts_model: "aura-2-thalia-en", llm_model: "" },
    Preset { name: "elevenlabs", base: "https://api.elevenlabs.io/v1", env: "ELEVENLABS_API_KEY", stt_model: "scribe_v1", tts_model: "eleven_flash_v2_5", llm_model: "" },
    Preset { name: "azure", base: "", env: "AZURE_SPEECH_KEY", stt_model: "", tts_model: "", llm_model: "" },
    // Any other OpenAI-compatible service: its base_url is required.
    Preset { name: "compatible", base: "", env: "", stt_model: "whisper-1", tts_model: "tts-1", llm_model: "" },
];

pub fn preset(name: &str) -> Option<&'static Preset> {
    PRESETS.iter().find(|p| p.name == name)
}

pub const STT: [&str; 12] = ["local", "openai", "groq", "mistral", "together", "fireworks", "gemini", "deepgram", "google", "elevenlabs", "azure", "compatible"];
pub const TTS: [&str; 11] = ["system", "openai", "gemini", "elevenlabs", "cartesia", "mistral", "groq", "google", "deepgram", "azure", "compatible"];
pub const LLM: [&str; 14] = ["openai", "anthropic", "gemini", "google", "mistral", "groq", "openrouter", "deepseek", "xai", "together", "fireworks", "ollama", "compatible", "off"];

/// The key variables and where each may go: an exact host, or a domain when it starts with '.'.
pub const KNOWN_ENV: [(&str, &str); 16] = [
    ("OPENAI_API_KEY", "api.openai.com"),
    ("GROQ_API_KEY", "api.groq.com"),
    ("ELEVENLABS_API_KEY", "api.elevenlabs.io"),
    ("MISTRAL_API_KEY", "api.mistral.ai"),
    ("TOGETHER_API_KEY", "api.together.xyz"),
    ("FIREWORKS_API_KEY", "api.fireworks.ai"),
    ("OPENROUTER_API_KEY", "openrouter.ai"),
    ("DEEPSEEK_API_KEY", "api.deepseek.com"),
    ("XAI_API_KEY", "api.x.ai"),
    ("ANTHROPIC_API_KEY", "api.anthropic.com"),
    ("DEEPGRAM_API_KEY", "api.deepgram.com"),
    ("GOOGLE_API_KEY", ".googleapis.com"),
    ("GEMINI_API_KEY", ".googleapis.com"),
    ("AZURE_SPEECH_KEY", ".speech.microsoft.com"),
    ("CARTESIA_API_KEY", "api.cartesia.ai"),
    ("OLLAMA_API_KEY", "127.0.0.1"),
];

/// Whether `host` is the place `rule` names (an exact host, or under a '.' domain).
pub fn host_matches(rule: &str, host: &str) -> bool {
    match rule.strip_prefix('.') {
        Some(domain) => host.ends_with(rule) && host.len() > domain.len(),
        None => host == rule,
    }
}

// ---- HTTP ----

fn read(r: Result<ureq::http::Response<ureq::Body>, ureq::Error>, what: &str) -> Result<Vec<u8>, String> {
    let resp = r.map_err(|e| format!("{what}: {e}"))?;
    let status = resp.status().as_u16();
    let mut raw = vec![];
    resp.into_body().with_config().limit(100 << 20).reader().read_to_end(&mut raw).map_err(|e| format!("{what}: {e}"))?;
    if !(200..300).contains(&status) {
        let hint = match status {
            401 | 403 => " (the key is refused: check it, and that this service is enabled for it)",
            429 => " (the service's quota or rate limit: wait, or check its plan)",
            _ => "",
        };
        return Err(format!("{what}: the API answered {status}{hint}: {}", String::from_utf8_lossy(&raw).chars().take(300).collect::<String>()));
    }
    Ok(raw)
}

/// One HTTP client for every service: its connections are kept and reused, so that a call's
/// turns don't each pay a new connection (TCP and TLS: 100 to 300 ms a request).
fn agent() -> ureq::Agent {
    static AGENT: std::sync::OnceLock<ureq::Agent> = std::sync::OnceLock::new();
    AGENT
        .get_or_init(|| {
            ureq::Agent::config_builder()
                .http_status_as_error(false)
                .timeout_global(Some(std::time::Duration::from_secs(120)))
                // Kept a minute: long enough between two turns of a call.
                .max_idle_age(std::time::Duration::from_secs(60))
                .build()
                .into()
        })
        .clone()
}

/// Opens the connection to a service before it is needed (the start of a call): its first
/// request doesn't wait for it. Whatever the answer.
pub fn warm(base: &str) {
    if base.starts_with("http") {
        let _ = agent().get(base).config().timeout_global(Some(std::time::Duration::from_secs(5))).build().call().map(|r| {
            let _ = r.into_body().with_config().limit(1 << 16).read_to_vec();
        });
    }
}

/// The 24 kHz sound some services send, at the calls' 16 kHz (linear, 2 samples out of 3).
fn from_24k(s: &[i16]) -> Vec<i16> {
    let n = s.len() * 2 / 3;
    (0..n)
        .map(|i| {
            let pos = i as f64 * 1.5;
            let a = s[pos as usize] as f64;
            let b = *s.get(pos as usize + 1).unwrap_or(&s[pos as usize]) as f64;
            (a + (b - a) * pos.fract()) as i16
        })
        .collect()
}

fn wav(samples: &[i16]) -> Vec<u8> {
    let mut out = Vec::with_capacity(44 + samples.len() * 2);
    let data = (samples.len() * 2) as u32;
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&16000u32.to_le_bytes());
    out.extend_from_slice(&32000u32.to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data.to_le_bytes());
    for s in samples {
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}

/// 16 kHz mono from a WAV's bytes (16-bit PCM; other rates resampled simply).
pub fn pcm_of_wav(raw: &[u8]) -> Result<Vec<i16>, String> {
    let tmp = crate::fsx::temp_file("prov", "wav");
    std::fs::write(&tmp, raw).map_err(|e| e.to_string())?;
    let r = crate::calls::read_wav(&tmp);
    let _ = std::fs::remove_file(&tmp);
    r
}

/// A language as the services want it with a region ("fr" → "fr-FR").
fn locale(lang: &str) -> String {
    match lang {
        "" => "en-US".into(),
        l if l.contains('-') => l.into(),
        "en" => "en-US".into(),
        "pt" => "pt-BR".into(),
        "zh" => "zh-CN".into(),
        "ja" => "ja-JP".into(),
        "ko" => "ko-KR".into(),
        "sv" => "sv-SE".into(),
        "da" => "da-DK".into(),
        "uk" => "uk-UA".into(),
        "ar" => "ar-SA".into(),
        "hi" => "hi-IN".into(),
        l => format!("{l}-{}", l.to_ascii_uppercase()),
    }
}

/// What a call to a service needs.
#[derive(Clone)]
pub struct Call<'a> {
    pub service: &'a str,
    pub base: String,
    pub key: Option<String>,
    pub model: String,
    pub voice: String,
    pub region: String,
}

fn need_key(c: &Call) -> Result<String, String> {
    c.key.clone().ok_or_else(|| format!("{} needs its API key: set api_key, or api_key_env ({}).", c.service, preset(c.service).map_or("", |p| p.env)))
}

// ---- Speech to text ----

/// The words of 16 kHz mono speech, or of an audio file's bytes (`file`: its name and bytes, sent
/// as they are where the service takes files). `{text, language}`.
pub fn transcribe(c: &Call, samples: &[i16], file: Option<(&str, &[u8])>, lang: &str) -> Result<Value, String> {
    match c.service {
        "deepgram" => {
            let key = need_key(c)?;
            let mut url = format!("{}/listen?model={}&smart_format=true", c.base, c.model);
            url += &if lang.is_empty() { "&detect_language=true".to_string() } else { format!("&language={lang}") };
            let body = wav(samples);
            let raw = read(agent().post(&url).header("authorization", &format!("Token {key}")).header("content-type", "audio/wav").send(&body[..]), "Deepgram")?;
            let v: Value = serde_json::from_slice(&raw).unwrap_or(Value::Null);
            let ch = &v["results"]["channels"][0];
            Ok(json!({ "text": ch["alternatives"][0]["transcript"].as_str().unwrap_or("").trim(), "language": ch["detected_language"].as_str().unwrap_or(lang) }))
        }
        "gemini" => {
            let key = need_key(c)?;
            let ask = if lang.is_empty() {
                "Transcribe this speech exactly, in the language it is spoken. One line with the spoken words only: no times, no speaker names, no comments. Nothing if there is no speech.".to_string()
            } else {
                format!("Transcribe this speech exactly (language: {lang}). One line with the spoken words only: no times, no speaker names, no comments. Nothing if there is no speech.")
            };
            let body = json!({
                "contents": [{ "parts": [
                    { "inline_data": { "mime_type": "audio/wav", "data": base64::engine::general_purpose::STANDARD.encode(wav(samples)) } },
                    { "text": ask },
                ] }],
                "generationConfig": { "temperature": 0 },
            });
            let url = format!("{}/models/{}:generateContent", gemini_base(c), c.model);
            let raw = read(agent().post(&url).header("x-goog-api-key", &key).header("content-type", "application/json").send(body.to_string()), "Gemini speech to text")?;
            let v: Value = serde_json::from_slice(&raw).unwrap_or(Value::Null);
            Ok(json!({ "text": gemini_text(&v).trim(), "language": lang }))
        }
        "google" => {
            let key = need_key(c)?;
            // The synchronous API takes up to a minute of audio: longer speech goes in parts.
            let mut words = vec![];
            for part in samples.chunks(16000 * 55) {
                let body = json!({
                    "config": { "encoding": "LINEAR16", "sampleRateHertz": 16000, "languageCode": locale(lang), "enableAutomaticPunctuation": true, "model": if c.model.is_empty() { "latest_long" } else { c.model.as_str() } },
                    "audio": { "content": base64::engine::general_purpose::STANDARD.encode(wav(part)) },
                });
                let raw = read(agent().post("https://speech.googleapis.com/v1/speech:recognize").header("x-goog-api-key", &key).header("content-type", "application/json").send(body.to_string()), "Google speech to text")?;
                let v: Value = serde_json::from_slice(&raw).unwrap_or(Value::Null);
                for r in v["results"].as_array().into_iter().flatten() {
                    if let Some(t) = r["alternatives"][0]["transcript"].as_str() {
                        words.push(t.trim().to_string());
                    }
                }
            }
            Ok(json!({ "text": words.join(" "), "language": lang }))
        }
        "elevenlabs" => {
            let key = need_key(c)?;
            let (name, bytes) = match file {
                Some((n, b)) => (n.to_string(), b.to_vec()),
                None => ("speech.wav".to_string(), wav(samples)),
            };
            let mut fields = vec![("model_id", if c.model.is_empty() { "scribe_v1".to_string() } else { c.model.clone() })];
            if !lang.is_empty() {
                fields.push(("language_code", lang.to_string()));
            }
            let (ct, body) = multipart(&fields, &name, &bytes);
            let raw = read(agent().post(&format!("{}/speech-to-text", c.base)).header("xi-api-key", &key).header("content-type", &ct).send(&body[..]), "ElevenLabs speech to text")?;
            let v: Value = serde_json::from_slice(&raw).unwrap_or(Value::Null);
            Ok(json!({ "text": v["text"].as_str().unwrap_or("").trim(), "language": v["language_code"].as_str().unwrap_or(lang) }))
        }
        "azure" => {
            let key = need_key(c)?;
            if c.region.is_empty() {
                return Err("Azure needs its region (region: \"westeurope\"…).".into());
            }
            let mut text = vec![];
            for part in samples.chunks(16000 * 55) {
                let url = format!("https://{}.stt.speech.microsoft.com/speech/recognition/conversation/cognitiveservices/v1?language={}&format=simple", c.region, locale(lang));
                let raw = read(agent().post(&url).header("ocp-apim-subscription-key", &key).header("content-type", "audio/wav; codecs=audio/pcm; samplerate=16000").send(&wav(part)[..]), "Azure speech to text")?;
                let v: Value = serde_json::from_slice(&raw).unwrap_or(Value::Null);
                if let Some(t) = v["DisplayText"].as_str() {
                    text.push(t.trim().to_string());
                }
            }
            Ok(json!({ "text": text.join(" "), "language": lang }))
        }
        // OpenAI and every compatible service.
        _ => {
            let (name, bytes) = match file {
                Some((n, b)) => (n.to_string(), b.to_vec()),
                None => ("speech.wav".to_string(), wav(samples)),
            };
            let mut fields = vec![("model", c.model.clone()), ("response_format", "json".to_string())];
            if !lang.is_empty() {
                fields.push(("language", lang.to_string()));
            }
            let (ct, body) = multipart(&fields, &name, &bytes);
            let mut req = agent().post(&format!("{}/audio/transcriptions", c.base)).header("content-type", &ct);
            if let Some(k) = &c.key {
                req = req.header("authorization", &format!("Bearer {k}"));
            }
            let raw = read(req.send(&body[..]), "speech to text")?;
            let v: Value = serde_json::from_slice(&raw).unwrap_or(Value::Null);
            Ok(json!({ "text": v["text"].as_str().unwrap_or_default().trim(), "language": v.get("language").cloned().unwrap_or(json!(lang)) }))
        }
    }
}

fn multipart(fields: &[(&str, String)], name: &str, bytes: &[u8]) -> (String, Vec<u8>) {
    let boundary = format!("mosaik{}", crate::text::now_ms());
    let mut body = vec![];
    for (k, v) in fields {
        body.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{k}\"\r\n\r\n{v}\r\n").as_bytes());
    }
    let safe: String = name.chars().filter(|c| c.is_ascii_alphanumeric() || ".-_".contains(*c)).collect();
    body.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{safe}\"\r\nContent-Type: application/octet-stream\r\n\r\n").as_bytes());
    body.extend_from_slice(bytes);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    (format!("multipart/form-data; boundary={boundary}"), body)
}

// ---- Text to speech ----

/// Text cut into parts of at most `max` characters, at the end of a sentence where it can, else
/// between two words.
fn pieces_of(text: &str, max: usize) -> Vec<String> {
    let mut out = vec![];
    let mut rest = text.trim();
    while rest.chars().count() > max {
        let cut: usize = rest.char_indices().nth(max).map_or(rest.len(), |(i, _)| i);
        let head = &rest[..cut];
        let at = head.rfind(|c| ".!?;…".contains(c)).map(|i| i + head[i..].chars().next().map_or(1, char::len_utf8)).filter(|&i| i > max / 3).or_else(|| head.rfind(' ')).unwrap_or(cut);
        out.push(rest[..at].trim().to_string());
        rest = rest[at..].trim_start();
    }
    if !rest.is_empty() {
        out.push(rest.to_string());
    }
    out
}

fn xml(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&apos;")
}

/// Words read aloud as 16 kHz mono.
pub fn speak(c: &Call, words: &str, lang: &str) -> Result<Vec<i16>, String> {
    match c.service {
        "elevenlabs" => crate::calls::elevenlabs(&need_key(c)?, &c.voice, &c.model, words, lang),
        "gemini" | "cartesia" => {
            let mut all = vec![];
            speak_stream(c, words, lang, &mut |p| all.extend(p))?;
            Ok(all)
        }
        "google" => {
            let key = need_key(c)?;
            let mut voice = json!({ "languageCode": locale(lang) });
            if !c.voice.is_empty() {
                voice["name"] = json!(c.voice);
            }
            let body = json!({ "input": { "text": words }, "voice": voice, "audioConfig": { "audioEncoding": "LINEAR16", "sampleRateHertz": 16000 } });
            let raw = read(agent().post("https://texttospeech.googleapis.com/v1/text:synthesize").header("x-goog-api-key", &key).header("content-type", "application/json").send(body.to_string()), "Google text to speech")?;
            let v: Value = serde_json::from_slice(&raw).unwrap_or(Value::Null);
            let audio = base64::engine::general_purpose::STANDARD.decode(v["audioContent"].as_str().unwrap_or("")).map_err(|e| format!("Google text to speech: {e}"))?;
            pcm_of_wav(&audio)
        }
        "deepgram" => {
            let key = need_key(c)?;
            let model = if c.voice.is_empty() { c.model.clone() } else { c.voice.clone() };
            let url = format!("{}/speak?model={model}&encoding=linear16&sample_rate=16000&container=none", c.base);
            let raw = read(agent().post(&url).header("authorization", &format!("Token {key}")).header("content-type", "application/json").send(json!({ "text": words }).to_string()), "Deepgram text to speech")?;
            Ok(raw.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect())
        }
        "azure" => {
            let key = need_key(c)?;
            if c.region.is_empty() {
                return Err("Azure needs its region (region: \"westeurope\"…).".into());
            }
            let loc = locale(lang);
            let voice = if c.voice.is_empty() {
                match loc.as_str() {
                    "fr-FR" => "fr-FR-DeniseNeural",
                    "de-DE" => "de-DE-KatjaNeural",
                    "es-ES" => "es-ES-ElviraNeural",
                    "it-IT" => "it-IT-ElsaNeural",
                    "pt-BR" => "pt-BR-FranciscaNeural",
                    _ => "en-US-JennyNeural",
                }
                .to_string()
            } else {
                c.voice.clone()
            };
            let ssml = format!("<speak version='1.0' xml:lang='{loc}'><voice name='{}'>{}</voice></speak>", xml(&voice), xml(words));
            let url = format!("https://{}.tts.speech.microsoft.com/cognitiveservices/v1", c.region);
            let raw = read(
                agent()
                    .post(&url)
                    .header("ocp-apim-subscription-key", &key)
                    .header("content-type", "application/ssml+xml")
                    .header("x-microsoft-outputformat", "riff-16khz-16bit-mono-pcm")
                    .header("user-agent", "mosaik-mcp")
                    .send(ssml),
                "Azure text to speech",
            )?;
            pcm_of_wav(&raw)
        }
        "mistral" => {
            let key = need_key(c)?;
            if c.voice.is_empty() {
                return Err("Mistral's voices need a voice: one of your saved voices' IDs (voice: \"<voice_id>\", from Mistral's console).".into());
            }
            let body = json!({ "model": c.model, "input": words, "voice_id": c.voice, "response_format": "wav" });
            let raw = read(agent().post(&format!("{}/audio/speech", c.base)).header("authorization", &format!("Bearer {key}")).header("content-type", "application/json").send(body.to_string()), "Mistral text to speech")?;
            let v: Value = serde_json::from_slice(&raw).unwrap_or(Value::Null);
            let audio = base64::engine::general_purpose::STANDARD.decode(v["audio_data"].as_str().unwrap_or("")).map_err(|e| format!("Mistral text to speech: {e}"))?;
            pcm_of_wav(&audio)
        }
        // Groq's Orpheus: WAV only, at most 200 characters a request: longer text in parts.
        "groq" => {
            let key = need_key(c)?;
            let voice = if c.voice.is_empty() { "troy" } else { &c.voice };
            let mut all = vec![];
            for part in pieces_of(words, 200) {
                let body = json!({ "model": c.model, "voice": voice, "input": part, "response_format": "wav" });
                let raw = read(agent().post(&format!("{}/audio/speech", c.base)).header("authorization", &format!("Bearer {key}")).header("content-type", "application/json").send(body.to_string()), "Groq text to speech")?;
                all.extend(pcm_of_wav(&raw)?);
            }
            Ok(all)
        }
        _ => {
            let voice = if c.voice.is_empty() { "alloy" } else { &c.voice };
            let mut req = agent().post(&format!("{}/audio/speech", c.base)).header("content-type", "application/json");
            if let Some(k) = &c.key {
                req = req.header("authorization", &format!("Bearer {k}"));
            }
            let raw = read(req.send(json!({ "model": c.model, "voice": voice, "input": words, "response_format": "wav" }).to_string()), "text to speech")?;
            pcm_of_wav(&raw)
        }
    }
}

/// `speak`, the sound handed as it comes (`on`, 16 kHz pieces) where the service streams it
/// (ElevenLabs, Deepgram, OpenAI): the first words are played before the rest is made. Others
/// hand it whole.
pub fn speak_stream(c: &Call, words: &str, lang: &str, on: &mut dyn FnMut(Vec<i16>)) -> Result<(), String> {
    let (req, rate24, what) = match c.service {
        "elevenlabs" => {
            let key = need_key(c)?;
            let voice = if c.voice.is_empty() { "21m00Tcm4TlvDq8ikWAM" } else { c.voice.as_str() };
            let model = if c.model.is_empty() { "eleven_flash_v2_5" } else { c.model.as_str() };
            let mut body = json!({ "text": words, "model_id": model });
            if lang.len() == 2 {
                body["language_code"] = json!(lang);
            }
            let url = format!("https://api.elevenlabs.io/v1/text-to-speech/{voice}/stream?output_format=pcm_16000&optimize_streaming_latency=3");
            (agent().post(&url).header("xi-api-key", key.trim()).header("content-type", "application/json").send(body.to_string()), false, "ElevenLabs")
        }
        "deepgram" => {
            let key = need_key(c)?;
            let model = if c.voice.is_empty() { c.model.clone() } else { c.voice.clone() };
            let url = format!("{}/speak?model={model}&encoding=linear16&sample_rate=16000&container=none", c.base);
            (agent().post(&url).header("authorization", &format!("Token {key}")).header("content-type", "application/json").send(json!({ "text": words }).to_string()), false, "Deepgram text to speech")
        }
        "gemini" => return gemini_speak(c, words, on),
        "cartesia" => {
            let key = need_key(c)?;
            if c.voice.is_empty() {
                return Err("Cartesia needs a voice: its voice ID (voice: \"<id>\", from play.cartesia.ai).".into());
            }
            let mut body = json!({
                "model_id": c.model, "transcript": words,
                "voice": { "mode": "id", "id": c.voice },
                "output_format": { "container": "raw", "encoding": "pcm_s16le", "sample_rate": 16000 },
            });
            if lang.len() == 2 {
                body["language"] = json!(lang);
            }
            let url = format!("{}/tts/bytes", c.base);
            (agent().post(&url).header("x-api-key", key.trim()).header("cartesia-version", "2025-04-16").header("content-type", "application/json").send(body.to_string()), false, "Cartesia")
        }
        "openai" => {
            let key = need_key(c)?;
            let voice = if c.voice.is_empty() { "alloy" } else { &c.voice };
            let body = json!({ "model": c.model, "voice": voice, "input": words, "response_format": "pcm" });
            (agent().post(&format!("{}/audio/speech", c.base)).header("authorization", &format!("Bearer {key}")).header("content-type", "application/json").send(body.to_string()), true, "OpenAI text to speech")
        }
        _ => {
            on(speak(c, words, lang)?);
            return Ok(());
        }
    };
    let resp = req.map_err(|e| format!("{what}: {e}"))?;
    if resp.status().as_u16() != 200 {
        return read(Ok(resp), what).map(|_| ());
    }
    let mut body = resp.into_body();
    let mut r = body.with_config().limit(50 << 20).reader();
    // About 0.1 s at a time; an odd byte waits for its pair.
    let mut buf = vec![0u8; if rate24 { 4800 } else { 3200 }];
    let mut carry: Vec<u8> = vec![];
    loop {
        let n = std::io::Read::read(&mut r, &mut buf).map_err(|e| format!("{what}: {e}"))?;
        if n == 0 {
            break;
        }
        carry.extend_from_slice(&buf[..n]);
        let even = carry.len() & !1;
        let samples: Vec<i16> = carry[..even].chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
        carry.drain(..even);
        if !samples.is_empty() {
            on(if rate24 { from_24k(&samples) } else { samples });
        }
    }
    Ok(())
}

/// Gemini's own API (speech to text and voices), next to its OpenAI-compatible one (the model).
fn gemini_base(c: &Call) -> String {
    c.base.trim_end_matches('/').trim_end_matches("/openai").to_string()
}

/// The text of a Gemini answer (all its parts).
fn gemini_text(v: &Value) -> String {
    v["candidates"][0]["content"]["parts"].as_array().into_iter().flatten().filter_map(|p| p["text"].as_str()).collect::<Vec<_>>().join("")
}

/// The 16 kHz samples of one piece of Gemini sound: raw 16-bit PCM at the rate its type names
/// (24 kHz so far), or a WAV.
fn gemini_audio(mime: &str, b64: &str) -> Result<Vec<i16>, String> {
    let raw = base64::engine::general_purpose::STANDARD.decode(b64).map_err(|e| format!("Gemini voice: {e}"))?;
    let mime = mime.to_ascii_lowercase();
    if mime.contains("wav") {
        return pcm_of_wav(&raw);
    }
    let rate = mime.split(';').find_map(|p| p.trim().strip_prefix("rate=").and_then(|r| r.parse::<u32>().ok())).unwrap_or(24000);
    let s: Vec<i16> = raw.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
    Ok(match rate {
        16000 => s,
        24000 => from_24k(&s),
        r => s.iter().enumerate().filter(|(i, _)| (*i as u64 * 16000 / r as u64) != ((*i as u64 + 1) * 16000 / r as u64)).map(|(_, v)| *v).collect(),
    })
}

/// A Gemini voice, streamed: each piece of sound handed as it comes (the first after about half a
/// second). The voice is one of Gemini's (Kore by default); it speaks the text's language.
fn gemini_speak(c: &Call, words: &str, on: &mut dyn FnMut(Vec<i16>)) -> Result<(), String> {
    let key = need_key(c)?;
    let voice = if c.voice.is_empty() { "Kore" } else { c.voice.as_str() };
    let body = json!({
        "contents": [{ "parts": [{ "text": words }] }],
        "generationConfig": { "responseModalities": ["AUDIO"], "speechConfig": { "voiceConfig": { "prebuiltVoiceConfig": { "voiceName": voice } } } },
    });
    let url = format!("{}/models/{}:streamGenerateContent?alt=sse", gemini_base(c), c.model);
    let resp = agent().post(&url).header("x-goog-api-key", &key).header("content-type", "application/json").send(body.to_string()).map_err(|e| format!("Gemini voice: {e}"))?;
    if resp.status().as_u16() != 200 {
        return read(Ok(resp), "Gemini voice").map(|_| ());
    }
    let mut body = resp.into_body();
    let r = std::io::BufReader::new(body.with_config().limit(50 << 20).reader());
    for line in std::io::BufRead::lines(r) {
        let line = line.map_err(|e| format!("Gemini voice: {e}"))?;
        let Some(data) = line.strip_prefix("data:") else { continue };
        let v: Value = serde_json::from_str(data.trim()).unwrap_or(Value::Null);
        for p in v["candidates"][0]["content"]["parts"].as_array().into_iter().flatten() {
            if let (Some(mime), Some(b64)) = (p["inlineData"]["mimeType"].as_str(), p["inlineData"]["data"].as_str()) {
                let s = gemini_audio(mime, b64)?;
                if !s.is_empty() {
                    on(s);
                }
            }
        }
    }
    Ok(())
}

// ---- A model that thinks ----

/// One answer of a chat model: `system` sets who it is, `turns` alternate ("user", "assistant").
pub fn think(c: &Call, system: &str, turns: &[(String, String)], max_tokens: u32) -> Result<String, String> {
    if c.service == "anthropic" {
        let key = need_key(c)?;
        let messages: Vec<Value> = turns.iter().map(|(r, t)| json!({ "role": r, "content": t })).collect();
        let body = json!({ "model": c.model, "max_tokens": max_tokens, "system": system, "messages": messages });
        let raw = read(
            agent().post(&format!("{}/messages", c.base)).header("x-api-key", &key).header("anthropic-version", "2023-06-01").header("content-type", "application/json").send(body.to_string()),
            "Anthropic",
        )?;
        let v: Value = serde_json::from_slice(&raw).unwrap_or(Value::Null);
        let text: String = v["content"].as_array().into_iter().flatten().filter_map(|b| b["text"].as_str()).collect::<Vec<_>>().join("");
        return Ok(text.trim().to_string());
    }
    let mut messages = vec![json!({ "role": "system", "content": system })];
    messages.extend(turns.iter().map(|(r, t)| json!({ "role": r, "content": t })));
    let body = json!({ "model": c.model, "messages": messages, "max_tokens": max_tokens });
    let mut req = agent().post(&format!("{}/chat/completions", c.base)).header("content-type", "application/json");
    if let Some(k) = &c.key {
        req = req.header("authorization", &format!("Bearer {k}"));
    }
    let raw = read(req.send(body.to_string()), c.service)?;
    let v: Value = serde_json::from_slice(&raw).unwrap_or(Value::Null);
    Ok(v["choices"][0]["message"]["content"].as_str().unwrap_or("").trim().to_string())
}

/// `think`, the answer handed piece by piece as the model writes it (`on`), so that it can be
/// said before it is all written. Returns the whole answer. A service that ignores streaming
/// answers in one piece: handed at once.
pub fn think_stream(c: &Call, system: &str, turns: &[(String, String)], max_tokens: u32, on: &mut dyn FnMut(&str)) -> Result<String, String> {
    let anthropic = c.service == "anthropic";
    let resp = if anthropic {
        let key = need_key(c)?;
        let messages: Vec<Value> = turns.iter().map(|(r, t)| json!({ "role": r, "content": t })).collect();
        let body = json!({ "model": c.model, "max_tokens": max_tokens, "system": system, "messages": messages, "stream": true });
        agent().post(&format!("{}/messages", c.base)).header("x-api-key", &key).header("anthropic-version", "2023-06-01").header("content-type", "application/json").send(body.to_string())
    } else {
        let mut messages = vec![json!({ "role": "system", "content": system })];
        messages.extend(turns.iter().map(|(r, t)| json!({ "role": r, "content": t })));
        let body = json!({ "model": c.model, "messages": messages, "max_tokens": max_tokens, "stream": true });
        let mut req = agent().post(&format!("{}/chat/completions", c.base)).header("content-type", "application/json");
        if let Some(k) = &c.key {
            req = req.header("authorization", &format!("Bearer {k}"));
        }
        req.send(body.to_string())
    };
    let what = if anthropic { "Anthropic" } else { c.service };
    let resp = resp.map_err(|e| format!("{what}: {e}"))?;
    let status = resp.status().as_u16();
    let streamed = resp.headers().get("content-type").and_then(|v| v.to_str().ok()).is_some_and(|t| t.starts_with("text/event-stream"));
    if !(200..300).contains(&status) || !streamed {
        // An error, or a whole answer: read as `think` reads it.
        let raw = read(Ok(resp), what)?;
        let v: Value = serde_json::from_slice(&raw).unwrap_or(Value::Null);
        let text = if anthropic {
            v["content"].as_array().into_iter().flatten().filter_map(|b| b["text"].as_str()).collect::<Vec<_>>().join("")
        } else {
            v["choices"][0]["message"]["content"].as_str().unwrap_or("").to_string()
        };
        let text = text.trim().to_string();
        on(&text);
        return Ok(text);
    }
    let mut body = resp.into_body();
    let reader = std::io::BufReader::new(body.with_config().limit(10 << 20).reader());
    let mut all = String::new();
    for line in std::io::BufRead::lines(reader) {
        let line = line.map_err(|e| format!("{what}: {e}"))?;
        let Some(data) = line.strip_prefix("data:").map(str::trim) else { continue };
        if data == "[DONE]" {
            break;
        }
        let v: Value = serde_json::from_str(data).unwrap_or(Value::Null);
        if v["type"] == "error" || v["error"].is_object() {
            return Err(format!("{what}: {}", v["error"]["message"].as_str().unwrap_or("error while answering")));
        }
        let piece = if anthropic { v["delta"]["text"].as_str() } else { v["choices"][0]["delta"]["content"].as_str() };
        if let Some(piece) = piece.filter(|p| !p.is_empty()) {
            all.push_str(piece);
            on(piece);
        }
        if anthropic && v["type"] == "message_stop" {
            break;
        }
    }
    Ok(all.trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts_and_locales() {
        assert!(host_matches(".googleapis.com", "speech.googleapis.com"));
        assert!(!host_matches(".googleapis.com", "googleapis.com.evil.example"));
        assert!(!host_matches(".googleapis.com", "evilgoogleapis.com"));
        assert!(host_matches("api.openai.com", "api.openai.com"));
        assert_eq!(locale("fr"), "fr-FR");
        assert_eq!(locale("en"), "en-US");
        assert_eq!(locale("pt-PT"), "pt-PT");
        for name in STT.iter().chain(TTS.iter()).chain(LLM.iter()) {
            assert!(matches!(*name, "local" | "system" | "off") || preset(name).is_some(), "{name}");
        }
        let w = wav(&[1, -1, 300]);
        assert_eq!(pcm_of_wav(&w).unwrap(), vec![1, -1, 300]);
    }

    /// A tiny local server answering like the services, for the adapters' requests.
    fn mock() -> String {
        use std::io::{BufRead, BufReader, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = format!("http://{}", l.local_addr().unwrap());
        std::thread::spawn(move || {
            for c in l.incoming().flatten() {
                let mut r = BufReader::new(c.try_clone().unwrap());
                let mut first = String::new();
                r.read_line(&mut first).unwrap();
                let (mut len, mut auth) = (0usize, String::new());
                loop {
                    let mut h = String::new();
                    r.read_line(&mut h).unwrap();
                    let lower = h.to_ascii_lowercase();
                    if let Some(v) = lower.strip_prefix("content-length:") {
                        len = v.trim().parse().unwrap();
                    }
                    if lower.starts_with("authorization:") || lower.starts_with("x-api-key:") || lower.starts_with("x-goog-api-key:") {
                        auth = h.split_once(':').unwrap().1.trim().to_string();
                    }
                    if h == "\r\n" {
                        break;
                    }
                }
                let mut body = vec![0u8; len];
                std::io::Read::read_exact(&mut r, &mut body).unwrap();
                let path = first.split(' ').nth(1).unwrap_or("").to_string();
                let out = if auth.is_empty() {
                    "{}".to_string()
                } else if path.contains(":streamGenerateContent") {
                    // Gemini's voice: two pieces of 0.15 s at 24 kHz, as server-sent events.
                    let piece: Vec<u8> = (0..3600).flat_map(|i: i32| ((i % 100) as i16 * 100).to_le_bytes()).collect();
                    let b64 = base64::engine::general_purpose::STANDARD.encode(&piece);
                    let mut sse = String::new();
                    for _ in 0..2 {
                        sse.push_str(&format!("data: {}\r\n\r\n", json!({ "candidates": [{ "content": { "parts": [{ "inlineData": { "mimeType": "audio/L16;codec=pcm;rate=24000", "data": b64 } }] } }] })));
                    }
                    let mut c = c;
                    let _ = write!(c, "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{sse}", sse.len());
                    continue;
                } else if path.contains(":generateContent") {
                    let v: Value = serde_json::from_slice(&body).unwrap();
                    let audio = v["contents"][0]["parts"][0]["inline_data"]["data"].as_str().unwrap_or("");
                    json!({ "candidates": [{ "content": { "parts": [{ "text": format!(" heard {} base64 bytes \n", audio.len()) }] } }] }).to_string()
                } else if path.contains("/listen") {
                    json!({ "results": { "channels": [{ "alternatives": [{ "transcript": "bonjour deepgram" }], "detected_language": "fr" }] } }).to_string()
                } else if path.contains("/speak") || path.ends_with("/audio/speech") {
                    // 0.3 s of sound (raw 16-bit; at 24 kHz for /audio/speech's pcm).
                    let n = if path.ends_with("/audio/speech") { 7200 } else { 4800 };
                    let raw: Vec<u8> = (0..n).flat_map(|i: i32| ((i % 100) as i16 * 100).to_le_bytes()).collect();
                    let mut c = c;
                    let _ = write!(c, "HTTP/1.1 200 OK\r\ncontent-type: application/octet-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n", raw.len());
                    let _ = c.write_all(&raw);
                    continue;
                } else if path.ends_with("/audio/transcriptions") {
                    json!({ "text": format!("heard {} bytes", body.len()) }).to_string()
                } else if path.ends_with("/chat/completions") && serde_json::from_slice::<Value>(&body).unwrap()["stream"] == true {
                    let mut c = c;
                    let mut sse = String::new();
                    for w in ["Bonjour. ", "Ça va ", "très bien !"] {
                        sse.push_str(&format!("data: {}\n\n", json!({ "choices": [{ "delta": { "content": w } }] })));
                    }
                    sse.push_str("data: [DONE]\n\n");
                    let _ = write!(c, "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{sse}", sse.len());
                    continue;
                } else if path.ends_with("/messages") && serde_json::from_slice::<Value>(&body).unwrap()["stream"] == true {
                    let mut c = c;
                    let mut sse = String::new();
                    for w in ["Hello ", "there."] {
                        sse.push_str(&format!("event: content_block_delta\ndata: {}\n\n", json!({ "type": "content_block_delta", "delta": { "type": "text_delta", "text": w } })));
                    }
                    sse.push_str("event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n");
                    let _ = write!(c, "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{sse}", sse.len());
                    continue;
                } else if path.ends_with("/chat/completions") {
                    let v: Value = serde_json::from_slice(&body).unwrap();
                    json!({ "choices": [{ "message": { "content": format!("{} turns", v["messages"].as_array().unwrap().len()) } }] }).to_string()
                } else if path.ends_with("/messages") {
                    let v: Value = serde_json::from_slice(&body).unwrap();
                    json!({ "content": [{ "type": "text", "text": format!("system: {}", v["system"].as_str().unwrap()) }] }).to_string()
                } else {
                    "{}".to_string()
                };
                let mut c = c;
                let _ = write!(c, "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{out}", out.len());
            }
        });
        addr
    }

    #[test]
    fn the_adapters_speak_each_service() {
        let base = mock();
        let call = |service: &'static str, model: &str| Call { service, base: format!("{base}/v1"), key: Some("k".into()), model: model.into(), voice: String::new(), region: String::new() };
        let t = transcribe(&call("deepgram", "nova-3"), &[0i16; 1600], None, "").unwrap();
        assert_eq!(t["text"], "bonjour deepgram");
        assert_eq!(t["language"], "fr");
        let t = transcribe(&call("groq", "whisper"), &[], Some(("a.ogg", b"12345")), "fr").unwrap();
        let n: usize = t["text"].as_str().unwrap().split(' ').nth(1).unwrap().parse().unwrap();
        assert!(n > 5 && n < 1000, "the file and its fields, as multipart");
        assert_eq!(think(&call("openai", "m"), "be brief", &[("user".into(), "hi".into())], 10).unwrap(), "2 turns");
        // The voice handed as it comes, at 16 kHz whatever the service sends.
        for (service, model) in [("deepgram", "aura-2-thalia-en"), ("openai", "gpt-4o-mini-tts")] {
            let mut got = 0usize;
            let mut pieces = 0;
            speak_stream(&call(service, model), "Bonjour.", "fr", &mut |s| {
                got += s.len();
                pieces += 1;
            })
            .unwrap();
            assert_eq!(got, 4800, "{service}: 0.3 s at 16 kHz");
            assert!(pieces >= 1);
        }
        assert_eq!(from_24k(&[0, 300, 600, 900, 1200, 1500]), vec![0, 450, 900, 1350]);
        // Gemini: speech to text on its own API next to the OpenAI-compatible one, and its voice
        // streamed (24 kHz pieces, at 16 kHz here).
        let gemini = |model: &str| Call { service: "gemini", base: format!("{base}/v1beta/openai"), key: Some("k".into()), model: model.into(), voice: String::new(), region: String::new() };
        let t = transcribe(&gemini("gemini-3.1-flash-lite"), &[0i16; 1600], None, "fr").unwrap();
        assert!(t["text"].as_str().unwrap().starts_with("heard ") && t["text"].as_str().unwrap().ends_with("bytes"), "{t}");
        let mut got = vec![];
        speak_stream(&gemini("gemini-3.8-flash-lite-tts"), "Bonjour.", "fr", &mut |s| got.push(s.len())).unwrap();
        assert_eq!(got, vec![2400, 2400]);
        assert_eq!(speak(&gemini("gemini-3.8-flash-lite-tts"), "Bonjour.", "fr").unwrap().len(), 4800);
        assert_eq!(gemini_audio("audio/l16; rate=16000; channels=1", &base64::engine::general_purpose::STANDARD.encode([1u8, 0, 2, 0])).unwrap(), vec![1, 2]);
        let parts = pieces_of(&"Une phrase assez longue pour le test. ".repeat(12), 200);
        assert!(parts.len() >= 3 && parts.iter().all(|p| p.chars().count() <= 200 && p.ends_with('.')), "{parts:?}");
        assert_eq!(pieces_of(&"é".repeat(250), 200).iter().map(|p| p.chars().count()).sum::<usize>(), 250);
        // Cartesia: a voice ID is needed.
        let cartesia = Call { service: "cartesia", base: base.clone(), key: Some("k".into()), model: "sonic-2".into(), voice: String::new(), region: String::new() };
        assert!(speak(&cartesia, "Bonjour.", "fr").unwrap_err().contains("voice"));
        // Streamed: handed piece by piece; a service that ignores it, in one piece.
        let mut pieces = vec![];
        let all = think_stream(&call("openai", "m"), "be brief", &[("user".into(), "hi".into())], 10, &mut |p| pieces.push(p.to_string())).unwrap();
        assert_eq!((pieces.len(), all.as_str()), (3, "Bonjour. Ça va très bien !"));
        let mut pieces = vec![];
        let all = think_stream(&call("anthropic", "m"), "be brief", &[("user".into(), "hi".into())], 10, &mut |p| pieces.push(p.to_string())).unwrap();
        assert_eq!((pieces, all.as_str()), (vec!["Hello ".to_string(), "there.".to_string()], "Hello there."));
        assert_eq!(think(&call("anthropic", "m"), "be brief", &[("user".into(), "hi".into())], 10).unwrap(), "system: be brief");
        let mut no_key = call("deepgram", "nova-3");
        no_key.key = None;
        assert!(transcribe(&no_key, &[0i16; 10], None, "").unwrap_err().contains("DEEPGRAM_API_KEY"));
    }
}
