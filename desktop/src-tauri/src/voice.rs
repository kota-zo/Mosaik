//! Voice messages: recorded from the microphone here (cpal) and encoded to Ogg/Opus (what
//! WhatsApp, Telegram and the others take), as the Android app's OggOpus.kt does.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use serde::Serialize;
use tauri::AppHandle;

const RATE: u32 = 48_000;
const FRAME: usize = 960; // 20 ms at 48 kHz

struct Recording {
    stop: Arc<AtomicBool>,
    samples: Arc<Mutex<Vec<f32>>>,
    rate: Arc<Mutex<u32>>,
    thread: std::thread::JoinHandle<()>,
}

fn current() -> &'static Mutex<Option<Recording>> {
    static R: std::sync::OnceLock<Mutex<Option<Recording>>> = std::sync::OnceLock::new();
    R.get_or_init(Default::default)
}

#[tauri::command]
pub fn voice_start() -> Result<(), String> {
    let mut cur = current().lock().unwrap();
    if let Some(old) = cur.take() {
        old.stop.store(true, Ordering::Relaxed);
    }
    let stop = Arc::new(AtomicBool::new(false));
    let samples: Arc<Mutex<Vec<f32>>> = Default::default();
    let rate = Arc::new(Mutex::new(RATE));
    let (tx, rx) = std::sync::mpsc::channel::<Result<(), String>>();
    let (s2, st2, r2) = (samples.clone(), stop.clone(), rate.clone());
    // cpal streams stay on the thread that made them.
    let thread = std::thread::spawn(move || {
        let host = cpal::default_host();
        let Some(dev) = host.default_input_device() else {
            let _ = tx.send(Err("No microphone found.".into()));
            return;
        };
        let cfg = match dev.default_input_config() {
            Ok(c) => c,
            Err(e) => {
                let _ = tx.send(Err(e.to_string()));
                return;
            }
        };
        *r2.lock().unwrap() = cfg.sample_rate().0;
        let ch = cfg.channels() as usize;
        let stream = crate::calls::input_stream(&dev, &cfg, move |data: &[f32]| {
            let mut s = s2.lock().unwrap_or_else(|e| e.into_inner());
            for f in data.chunks(ch) {
                s.push(f.iter().sum::<f32>() / ch as f32);
            }
        });
        let stream = match stream {
            Ok(s) => s,
            Err(e) => {
                let _ = tx.send(Err(e));
                return;
            }
        };
        if let Err(e) = stream.play() {
            let _ = tx.send(Err(e.to_string()));
            return;
        }
        let _ = tx.send(Ok(()));
        while !st2.load(Ordering::Relaxed) {
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
        drop(stream);
    });
    rx.recv().map_err(|e| e.to_string())??;
    *cur = Some(Recording { stop, samples, rate, thread });
    Ok(())
}

#[derive(Serialize)]
pub struct Voice {
    path: String,
    duration_ms: i64,
    /// 64 values, 0..1024 (the engine's scale, as Matrix's).
    waveform: Vec<i64>,
}

/// Stops the recording; with `keep`, encodes it and returns the file to send.
#[tauri::command]
pub async fn voice_stop(app: AppHandle, keep: bool) -> Result<Option<Voice>, String> {
    let Some(rec) = current().lock().unwrap().take() else { return Ok(None) };
    rec.stop.store(true, Ordering::Relaxed);
    let _ = rec.thread.join();
    if !keep {
        return Ok(None);
    }
    let raw = std::mem::take(&mut *rec.samples.lock().unwrap());
    let from = *rec.rate.lock().unwrap();
    tauri::async_runtime::spawn_blocking(move || encode(&app, &raw, from)).await.map_err(|e| e.to_string())?.map(Some)
}

fn resample(input: &[f32], from: u32, to: u32) -> Vec<f32> {
    if from == to || input.is_empty() {
        return input.to_vec();
    }
    let n = (input.len() as u64 * to as u64 / from as u64) as usize;
    let step = from as f64 / to as f64;
    (0..n)
        .map(|i| {
            let x = i as f64 * step;
            let j = x as usize;
            let t = (x - j as f64) as f32;
            let a = input[j.min(input.len() - 1)];
            let b = input[(j + 1).min(input.len() - 1)];
            a + (b - a) * t
        })
        .collect()
}

fn encode(app: &AppHandle, raw: &[f32], from: u32) -> Result<Voice, String> {
    let pcm = resample(raw, from, RATE);
    let duration_ms = (pcm.len() as i64 * 1000) / RATE as i64;
    // Waveform: 64 buckets of RMS, scaled so the loudest is 1024.
    let n = 64;
    let chunk = (pcm.len() / n).max(1);
    let rms: Vec<f32> = (0..n)
        .map(|i| {
            let s = &pcm[(i * chunk).min(pcm.len())..((i + 1) * chunk).min(pcm.len())];
            if s.is_empty() { 0.0 } else { (s.iter().map(|x| x * x).sum::<f32>() / s.len() as f32).sqrt() }
        })
        .collect();
    let max = rms.iter().cloned().fold(0.0001f32, f32::max);
    let waveform = rms.iter().map(|v| ((v / max) * 1024.0) as i64).collect();

    let mut enc = opus_pure::OpusEncoder::new(RATE as i32, 1, opus_pure::Application::Voip).map_err(|e| e.to_string())?;
    let head = opus_pure::OpusHead::for_encoder(&enc, RATE);
    let dir = crate::engine::data_dir(app).join("cache").join("outgoing");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    let path = dir.join(format!("voice-{stamp}.ogg"));
    let file = std::io::BufWriter::new(std::fs::File::create(&path).map_err(|e| e.to_string())?);
    let mut w = opus_pure::OggOpusWriter::new(file, head).map_err(|e| e.to_string())?;
    let mut out = vec![0u8; opus_pure::MAX_PACKET_BYTES];
    for f in pcm.chunks(FRAME) {
        let mut frame = f.to_vec();
        frame.resize(FRAME, 0.0);
        let len = enc.encode(&frame, FRAME, &mut out).map_err(|e| e.to_string())?;
        w.write_packet(&out[..len]).map_err(|e| e.to_string())?;
    }
    w.finish().map_err(|e| e.to_string())?;
    Ok(Voice { path: path.to_string_lossy().to_string(), duration_ms, waveform })
}
