//! Voice messages to text: the models the engine's whisper.cpp reads (Transcriber.kt on
//! Android). A model is downloaded once, when the user asks for it, checked, and kept in the
//! data folder; then neither the sound nor the text leaves the computer.

use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tauri::ipc::{InvokeBody, Request};
use tauri::{AppHandle, Emitter};

const SOURCE: &str = "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/";

/// (id, file, size, sha256, memory in GB it is comfortable with), as on the phone.
const MODELS: [(&str, &str, u64, &str, f64); 4] = [
    ("TINY", "ggml-tiny-q5_1.bin", 32_152_673, "818710568da3ca15689e31a743197b520007872ff9576237bda97bd1b469c3d7", 0.0),
    ("BASE", "ggml-base-q5_1.bin", 59_707_625, "422f1ae452ade6f30a004d7e5c6a43195e4433bc370bf23fac9cc591f01a8898", 2.5),
    ("SMALL", "ggml-small-q5_1.bin", 190_085_487, "ae85e4a935d7a567bd102fe55afc16bb595bdb618e11b2fc7591bc08120411bb", 5.0),
    ("TURBO", "ggml-large-v3-turbo-q5_0.bin", 574_041_195, "394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2", 9.0),
];

static CANCEL: AtomicBool = AtomicBool::new(false);
static BUSY: AtomicBool = AtomicBool::new(false);

fn dir(app: &AppHandle) -> PathBuf {
    let d = crate::engine::data_dir(app).join("models");
    let _ = std::fs::create_dir_all(&d);
    d
}

fn model(id: &str) -> Result<(&'static str, &'static str, u64, &'static str, f64), String> {
    MODELS.iter().copied().find(|m| m.0 == id).ok_or_else(|| format!("unknown model {id}"))
}

fn has(app: &AppHandle, id: &str) -> bool {
    model(id).is_ok_and(|m| std::fs::metadata(dir(app).join(m.1)).is_ok_and(|f| f.len() == m.2))
}

/// The computer's memory, in GB (0 when unknown).
fn ram_gb() -> f64 {
    #[cfg(target_os = "linux")]
    {
        let s = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
        let kb: f64 = s.lines().find(|l| l.starts_with("MemTotal:")).and_then(|l| l.split_whitespace().nth(1)).and_then(|n| n.parse().ok()).unwrap_or(0.0);
        kb / 1_048_576.0
    }
    #[cfg(not(target_os = "linux"))]
    {
        0.0
    }
}

/// The models, which are here, the one in use and the one this computer suits.
#[tauri::command]
pub fn whisper_models(app: AppHandle) -> Value {
    let ram = ram_gb();
    // A computer of unknown memory is taken as an 8 GB one.
    let ram_for = if ram > 0.0 { ram } else { 8.0 };
    let recommended = MODELS.iter().rev().find(|m| m.4 <= ram_for).map(|m| m.0).unwrap_or("TINY");
    let want = std::fs::read_to_string(dir(&app).join("chosen")).unwrap_or_default();
    let chosen = if has(&app, want.trim()) { Some(want.trim().to_string()) } else { MODELS.iter().rev().find(|m| has(&app, m.0)).map(|m| m.0.to_string()) };
    json!({
        "models": MODELS.iter().map(|m| json!({ "id": m.0, "size": m.2, "here": has(&app, m.0) })).collect::<Vec<_>>(),
        "recommended": recommended,
        "chosen": chosen,
        "path": chosen.as_deref().and_then(|c| model(c).ok()).map(|m| dir(&app).join(m.1).to_string_lossy().to_string()),
        "downloading": BUSY.load(Ordering::Relaxed),
    })
}

#[tauri::command]
pub fn whisper_choose(app: AppHandle, id: String) -> Result<(), String> {
    model(&id)?;
    std::fs::write(dir(&app).join("chosen"), &id).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn whisper_remove(app: AppHandle, id: String) -> Result<(), String> {
    let m = model(&id)?;
    let _ = std::fs::remove_file(dir(&app).join(m.1));
    let _ = std::fs::remove_file(dir(&app).join(format!("{}.part", m.1)));
    Ok(())
}

#[tauri::command]
pub fn whisper_cancel() {
    CANCEL.store(true, Ordering::Relaxed);
}

/// Downloads a model (from where it stopped last time), checks it and uses it. Progress is told
/// as "whisper-download" events: `{id, progress}` then `{id, done}` or `{id, error}`.
#[tauri::command]
pub fn whisper_download(app: AppHandle, id: String) -> Result<(), String> {
    let m = model(&id)?;
    if BUSY.swap(true, Ordering::SeqCst) {
        return Err("a download is already running".into());
    }
    CANCEL.store(false, Ordering::Relaxed);
    std::thread::spawn(move || {
        let r = fetch(&app, m);
        BUSY.store(false, Ordering::SeqCst);
        let _ = match r {
            Ok(()) => {
                let _ = std::fs::write(dir(&app).join("chosen"), m.0);
                app.emit("whisper-download", json!({ "id": m.0, "done": true }))
            }
            Err(e) => app.emit("whisper-download", json!({ "id": m.0, "error": e })),
        };
    });
    Ok(())
}

fn fetch(app: &AppHandle, m: (&str, &str, u64, &str, f64)) -> Result<(), String> {
    let (id, file, size, sha, _) = m;
    let part = dir(app).join(format!("{file}.part"));
    let mut have = std::fs::metadata(&part).map(|f| f.len()).unwrap_or(0);
    if have > size {
        let _ = std::fs::remove_file(&part);
        have = 0;
    }
    if have < size {
        let client = reqwest::blocking::Client::builder()
            .connect_timeout(std::time::Duration::from_secs(15))
            .build()
            .map_err(|e| e.to_string())?;
        let mut req = client.get(format!("{SOURCE}{file}"));
        if have > 0 {
            req = req.header("Range", format!("bytes={have}-"));
        }
        let mut res = req.send().map_err(|e| e.to_string())?;
        if !res.status().is_success() {
            return Err(format!("HTTP {}", res.status().as_u16()));
        }
        let append = res.status().as_u16() == 206;
        if !append {
            have = 0;
        }
        let mut out = std::fs::OpenOptions::new().create(true).write(true).append(append).truncate(!append).open(&part).map_err(|e| e.to_string())?;
        let mut buf = vec![0u8; 1 << 16];
        let mut told = 0u64;
        loop {
            if CANCEL.load(Ordering::Relaxed) {
                return Err("canceled".into());
            }
            let n = res.read(&mut buf).map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            out.write_all(&buf[..n]).map_err(|e| e.to_string())?;
            have += n as u64;
            if have - told > 400_000 {
                told = have;
                let _ = app.emit("whisper-download", json!({ "id": id, "progress": have as f64 / size as f64 }));
            }
        }
    }
    let mut sum = Sha256::new();
    let mut f = std::fs::File::open(&part).map_err(|e| e.to_string())?;
    std::io::copy(&mut f, &mut sum).map_err(|e| e.to_string())?;
    let got: String = sum.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if got != sha {
        let _ = std::fs::remove_file(&part);
        return Err("damaged".into());
    }
    std::fs::rename(&part, dir(app).join(file)).map_err(|e| e.to_string())
}

/// Keeps a voice message's sound, decoded by the interface (16 kHz mono floats), for the engine
/// to read; returns its path. The caller removes it once transcribed.
#[tauri::command]
pub fn whisper_pcm(app: AppHandle, request: Request<'_>) -> Result<String, String> {
    let InvokeBody::Raw(pcm) = request.body() else { return Err("raw body expected".into()) };
    let d = crate::engine::data_dir(&app).join("cache");
    std::fs::create_dir_all(&d).map_err(|e| e.to_string())?;
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let p = d.join(format!("voice-{stamp}.f32"));
    std::fs::write(&p, pcm).map_err(|e| e.to_string())?;
    Ok(p.to_string_lossy().to_string())
}

#[tauri::command]
pub fn whisper_pcm_done(app: AppHandle, path: String) {
    let d = crate::engine::data_dir(&app).join("cache");
    let p = PathBuf::from(&path);
    if p.parent() == Some(d.as_path()) && p.extension().is_some_and(|e| e == "f32") {
        let _ = std::fs::remove_file(p);
    }
}
