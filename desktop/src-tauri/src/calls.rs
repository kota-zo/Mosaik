//! Call sound: what Android's AudioLink does, with the computer's microphone and speakers
//! (cpal). The engine takes and gives 16 kHz mono 16-bit PCM, 20 ms at a time; the devices run
//! at their own rate and channel count, converted here.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use serde_json::Value;
use tauri::{AppHandle, Manager};

use crate::engine::EngineSlot;

const RATE: u32 = 16_000;
const FRAME: usize = (RATE / 50) as usize; // 20 ms

/// The call whose sound runs, and the flag that stops it.
fn active() -> &'static Mutex<Option<(String, Arc<AtomicBool>)>> {
    static A: std::sync::OnceLock<Mutex<Option<(String, Arc<AtomicBool>)>>> = std::sync::OnceLock::new();
    A.get_or_init(Default::default)
}

/// Follows the engine's "call" changes: sound on while a call connects or is up, off after.
pub fn on_change(app: &AppHandle, change_json: &str) {
    if !change_json.contains("\"call\"") {
        return;
    }
    let Ok(v) = serde_json::from_str::<Value>(change_json) else { return };
    if v["kind"] != "call" {
        return;
    }
    let d = &v["data"];
    let id = d["id"].as_str().unwrap_or_default().to_string();
    let state = d["state"].as_str().unwrap_or_default();
    match state {
        "connecting" | "connected" if !id.is_empty() => start(app, id),
        "ended" => {
            stop(&id);
            crate::video::forget(&id);
        }
        _ => {}
    }
}

fn stop(id: &str) {
    let mut a = active().lock().unwrap();
    if a.as_ref().is_some_and(|(cur, _)| id.is_empty() || cur == id) {
        if let Some((_, flag)) = a.take() {
            flag.store(true, Ordering::Relaxed);
        }
    }
}

fn start(app: &AppHandle, id: String) {
    let flag = {
        let mut a = active().lock().unwrap();
        if a.as_ref().is_some_and(|(cur, _)| *cur == id) {
            return;
        }
        if let Some((_, old)) = a.take() {
            old.store(true, Ordering::Relaxed);
        }
        let flag = Arc::new(AtomicBool::new(false));
        *a = Some((id.clone(), flag.clone()));
        flag
    };
    let app = app.clone();
    std::thread::Builder::new()
        .name("call-audio".into())
        .spawn(move || {
            if let Err(e) = pump(&app, &id, &flag) {
                log::warn!("call audio: {e}");
            }
        })
        .ok();
}

/// Linear resampling of mono samples from one rate to another.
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

/// A microphone stream whatever the device's sample format (many give 16-bit integers, not
/// floats): `on_data` gets interleaved samples as floats.
pub fn input_stream(dev: &cpal::Device, cfg: &cpal::SupportedStreamConfig, on_data: impl FnMut(&[f32]) + Send + 'static) -> Result<cpal::Stream, String> {
    use cpal::SampleFormat as F;
    fn build<T>(dev: &cpal::Device, config: &cpal::StreamConfig, mut on_data: impl FnMut(&[f32]) + Send + 'static) -> Result<cpal::Stream, String>
    where
        T: cpal::SizedSample,
        f32: cpal::FromSample<T>,
    {
        let mut buf: Vec<f32> = Vec::new();
        dev.build_input_stream(
            config,
            move |data: &[T], _| {
                buf.clear();
                buf.extend(data.iter().map(|s| cpal::Sample::to_sample::<f32>(*s)));
                on_data(&buf);
            },
            |e| log::warn!("microphone: {e}"),
            None,
        )
        .map_err(|e| e.to_string())
    }
    let config = cfg.config();
    match cfg.sample_format() {
        F::F32 => build::<f32>(dev, &config, on_data),
        F::I16 => build::<i16>(dev, &config, on_data),
        F::U16 => build::<u16>(dev, &config, on_data),
        F::I32 => build::<i32>(dev, &config, on_data),
        F::U32 => build::<u32>(dev, &config, on_data),
        F::I8 => build::<i8>(dev, &config, on_data),
        F::U8 => build::<u8>(dev, &config, on_data),
        F::F64 => build::<f64>(dev, &config, on_data),
        f => Err(format!("microphone sample format {f} not supported")),
    }
}

/// A speaker stream whatever the device's sample format: `fill` writes interleaved floats.
fn output_stream(dev: &cpal::Device, cfg: &cpal::SupportedStreamConfig, fill: impl FnMut(&mut [f32]) + Send + 'static) -> Result<cpal::Stream, String> {
    use cpal::SampleFormat as F;
    fn build<T>(dev: &cpal::Device, config: &cpal::StreamConfig, mut fill: impl FnMut(&mut [f32]) + Send + 'static) -> Result<cpal::Stream, String>
    where
        T: cpal::SizedSample + cpal::FromSample<f32>,
    {
        let mut buf: Vec<f32> = Vec::new();
        dev.build_output_stream(
            config,
            move |data: &mut [T], _| {
                buf.clear();
                buf.resize(data.len(), 0.0);
                fill(&mut buf);
                for (d, s) in data.iter_mut().zip(&buf) {
                    *d = T::from_sample(*s);
                }
            },
            |e| log::warn!("speakers: {e}"),
            None,
        )
        .map_err(|e| e.to_string())
    }
    let config = cfg.config();
    match cfg.sample_format() {
        F::F32 => build::<f32>(dev, &config, fill),
        F::I16 => build::<i16>(dev, &config, fill),
        F::U16 => build::<u16>(dev, &config, fill),
        F::I32 => build::<i32>(dev, &config, fill),
        F::U32 => build::<u32>(dev, &config, fill),
        F::I8 => build::<i8>(dev, &config, fill),
        F::U8 => build::<u8>(dev, &config, fill),
        F::F64 => build::<f64>(dev, &config, fill),
        f => Err(format!("speaker sample format {f} not supported")),
    }
}

fn pump(app: &AppHandle, id: &str, stop: &AtomicBool) -> Result<(), String> {
    let engine = app.state::<EngineSlot>().wait()?;
    let host = cpal::default_host();
    let mic_q: Arc<Mutex<VecDeque<f32>>> = Default::default();
    let out_q: Arc<Mutex<VecDeque<f32>>> = Default::default();

    // Microphone (optional: without one the call is listen-only, as on Android).
    let mut in_rate = RATE;
    let input = host.default_input_device().and_then(|dev| {
        let cfg = dev.default_input_config().ok()?;
        in_rate = cfg.sample_rate().0;
        let ch = cfg.channels() as usize;
        let q = mic_q.clone();
        // Half a second at most: an engine that falls behind doesn't build delay.
        let cap = (in_rate / 2) as usize;
        let stream = input_stream(&dev, &cfg, move |data: &[f32]| {
            let mut q = q.lock().unwrap_or_else(|e| e.into_inner());
            for f in data.chunks(ch) {
                q.push_back(f.iter().sum::<f32>() / ch as f32);
            }
            while q.len() > cap {
                q.pop_front();
            }
        })
        .map_err(|e| log::warn!("microphone: {e}"))
        .ok()?;
        stream.play().ok()?;
        Some(stream)
    });
    if input.is_none() {
        log::warn!("no microphone: the call is listen-only");
    }

    let out_dev = host.default_output_device().ok_or("no speakers")?;
    let out_cfg = out_dev.default_output_config().map_err(|e| e.to_string())?;
    let out_rate = out_cfg.sample_rate().0;
    let out_ch = out_cfg.channels() as usize;
    let q = out_q.clone();
    let output = output_stream(&out_dev, &out_cfg, move |data: &mut [f32]| {
        let mut q = q.lock().unwrap_or_else(|e| e.into_inner());
        for f in data.chunks_mut(out_ch) {
            let s = q.pop_front().unwrap_or(0.0);
            f.iter_mut().for_each(|x| *x = s);
        }
    })?;
    output.play().map_err(|e| e.to_string())?;
    log::info!("call audio on: mic {in_rate} Hz, speakers {out_rate} Hz × {out_ch}");

    let mut next = Instant::now();
    let in_frame = (in_rate / 50) as usize;
    while !stop.load(Ordering::Relaxed) {
        next += Duration::from_millis(20);
        let mic: Vec<f32> = {
            let mut q = mic_q.lock().unwrap();
            if q.len() >= in_frame { q.drain(..in_frame).collect() } else { Vec::new() }
        };
        let pcm: Vec<u8> = if mic.is_empty() {
            Vec::new()
        } else {
            let mut m = resample(&mic, in_rate, RATE);
            m.resize(FRAME, 0.0);
            m.iter().flat_map(|s| ((s.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes()).collect()
        };
        if let Some(out) = engine.call_audio(id.to_string(), pcm) {
            let samples: Vec<f32> = out.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0).collect();
            let up = resample(&samples, RATE, out_rate);
            let mut q = out_q.lock().unwrap();
            q.extend(up);
            // 200 ms at most queued for the speakers.
            let max = (out_rate / 5) as usize;
            while q.len() > max {
                q.pop_front();
            }
        }
        let now = Instant::now();
        if next > now {
            std::thread::sleep(next - now);
        } else {
            next = now;
        }
    }
    drop(input);
    drop(output);
    log::info!("call audio off");
    Ok(())
}
