//! Voice messages to text, on the phone or the computer: whisper.cpp with a model the user chose and downloaded.
//! Nothing of it leaves the phone.

use crate::engine::{Engine, EngineError};

type R<T> = Result<T, EngineError>;

/// Whether this phone's processor has what the model needs (64-bit ARM with dot products and
/// half floats: nearly every phone since 2018).
pub fn supported() -> bool {
    #[cfg(all(target_os = "android", target_arch = "aarch64"))]
    {
        std::arch::is_aarch64_feature_detected!("dotprod") && std::arch::is_aarch64_feature_detected!("fp16")
    }
    // A computer: whisper.cpp is built for AVX2 processors (nearly every one since 2013).
    #[cfg(all(target_arch = "x86_64", any(target_os = "linux", target_os = "windows")))]
    {
        std::arch::is_x86_feature_detected!("avx2") && std::arch::is_x86_feature_detected!("fma") && std::arch::is_x86_feature_detected!("f16c")
    }
    #[cfg(not(any(all(target_os = "android", target_arch = "aarch64"), all(target_arch = "x86_64", any(target_os = "linux", target_os = "windows")))))]
    {
        false
    }
}

#[cfg(any(all(target_os = "android", target_arch = "aarch64"), all(target_arch = "x86_64", any(target_os = "linux", target_os = "windows"))))]
mod whisper {
    use std::sync::Mutex;
    use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters};

    /// The model last used, kept between two messages.
    static LOADED: Mutex<Option<(String, WhisperContext)>> = Mutex::new(None);

    pub fn release() {
        if let Ok(mut l) = LOADED.try_lock() {
            *l = None;
        }
    }

    pub fn run(model: &str, pcm: &[f32], language: &str, mut progress: impl FnMut(i32) + Send + 'static) -> Result<(String, String), String> {
        let mut loaded = LOADED.lock().unwrap_or_else(|e| e.into_inner());
        if loaded.as_ref().is_none_or(|(p, _)| p != model) {
            *loaded = None;
            let ctx = WhisperContext::new_with_params(model, WhisperContextParameters::default()).map_err(|e| format!("the model can't be read: {e}"))?;
            *loaded = Some((model.to_string(), ctx));
        }
        let ctx = &loaded.as_ref().unwrap().1;
        let mut state = ctx.create_state().map_err(|e| e.to_string())?;
        let mut p = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
        let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
        p.set_n_threads(cores.saturating_sub(2).clamp(2, 4) as i32);
        p.set_language(Some(if language.is_empty() { "auto" } else { language }));
        p.set_translate(false);
        p.set_no_context(true);
        p.set_suppress_blank(true);
        p.set_print_progress(false);
        p.set_print_realtime(false);
        p.set_print_special(false);
        p.set_print_timestamps(false);
        // A short message does not need the model to look at 30 seconds.
        let secs = pcm.len() as f32 / 16_000.0;
        if secs < 24.0 {
            p.set_audio_ctx(((secs * 50.0) as i32 + 256).clamp(768, 1500));
        }
        p.set_progress_callback_safe::<Option<Box<dyn FnMut(i32)>>, Box<dyn FnMut(i32)>>(Some(Box::new(move |n| progress(n))));
        state.full(p, pcm).map_err(|e| e.to_string())?;
        let mut text = String::new();
        for i in 0..state.full_n_segments() {
            if let Some(s) = state.get_segment(i) {
                text.push_str(&s.to_str_lossy().map_err(|e| e.to_string())?);
            }
        }
        let lang = whisper_rs::get_lang_str(state.full_lang_id_from_state()).unwrap_or_default().to_string();
        Ok((text.trim().to_string(), lang))
    }
}

#[uniffi::export]
impl Engine {
    pub fn transcribe_supported(&self) -> bool {
        supported()
    }

    /// The text of a voice message: `pcm` is a file of 16 kHz mono float samples, `language` empty to
    /// find it. Progress is told as "transcript" events. `{text, language}`.
    pub fn transcribe(&self, room_id: String, event_id: String, model: String, pcm: String, language: String) -> R<String> {
        if !crate::premium::premium(&self.dir) {
            return Err(EngineError::msg("premium feature"));
        }
        if !supported() {
            return Err(EngineError::msg("this processor can't run the model"));
        }
        #[cfg(any(all(target_os = "android", target_arch = "aarch64"), all(target_arch = "x86_64", any(target_os = "linux", target_os = "windows"))))]
        {
            let raw = std::fs::read(&pcm).map_err(|e| EngineError::Failed(e.to_string()))?;
            let samples: Vec<f32> = raw.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect();
            let inbox = self.inbox.clone();
            let (room, event) = (room_id, event_id.clone());
            let (text, lang) = whisper::run(&model, &samples, &language, move |n| {
                inbox.emit("transcript", &room, &event, "", Some(serde_json::json!({ "progress": n })));
            })
            .map_err(EngineError::Failed)?;
            // Kept for the search and the notifications (fts.rs).
            let _ = crate::fts::set_transcript(&self.inbox.db(), &event_id, &text, &lang);
            return Ok(serde_json::json!({ "text": text, "language": lang }).to_string());
        }
        #[cfg(not(any(all(target_os = "android", target_arch = "aarch64"), all(target_arch = "x86_64", any(target_os = "linux", target_os = "windows")))))]
        {
            let _ = (room_id, event_id, model, pcm, language);
            Err(EngineError::msg("not on this device"))
        }
    }

    /// Frees the model's memory.
    pub fn transcribe_release(&self) {
        #[cfg(any(all(target_os = "android", target_arch = "aarch64"), all(target_arch = "x86_64", any(target_os = "linux", target_os = "windows"))))]
        whisper::release();
    }
}
