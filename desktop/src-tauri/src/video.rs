//! Call video: what Android's VideoLink does with MediaCodec, here with OpenH264 (BSD-2).
//! The camera is read by the interface (getUserMedia) and its frames come here as RGBA to be
//! encoded for the engine; the peer's frames (H.264, Annex-B) are decoded here and handed to the
//! interface as RGBA, the newest one each time it asks (it asks once per screen refresh).

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use openh264::decoder::Decoder;
use openh264::encoder::{BitRate, Encoder, EncoderConfig, FrameRate, IntraFramePeriod, Profile, RateControlMode, UsageType};
use openh264::formats::{RgbaSliceU8, YUVBuffer, YUVSource};
use openh264::OpenH264API;
use tauri::ipc::{InvokeBody, Request, Response};
use tauri::{AppHandle, Manager};

use crate::engine::EngineSlot;

const BITRATE: u32 = 700_000;
const FPS: f32 = 15.0;

struct Link {
    encoder: Option<(Encoder, usize, usize)>,
    decoder: Option<Decoder>,
}

// OpenH264's coders hold raw pointers: they are only ever used under this lock.
unsafe impl Send for Link {}

fn links() -> &'static Mutex<HashMap<String, Link>> {
    static L: OnceLock<Mutex<HashMap<String, Link>>> = OnceLock::new();
    L.get_or_init(Default::default)
}

/// Forgets a call's coders (the call ended).
pub fn forget(id: &str) {
    let mut l = links().lock().unwrap();
    if id.is_empty() {
        l.clear();
    } else {
        l.remove(id);
    }
}

fn header<'a>(req: &'a Request<'_>, name: &str) -> Result<&'a str, String> {
    req.headers().get(name).and_then(|v| v.to_str().ok()).ok_or_else(|| format!("missing {name}"))
}

/// One camera frame: the body is RGBA, `x-call`, `x-width` and `x-height` say what it is.
/// Answers whether the call wants our picture (false: stop sending).
#[tauri::command]
pub async fn call_video_send(app: AppHandle, request: Request<'_>) -> Result<bool, String> {
    let id = header(&request, "x-call")?.to_string();
    let w: usize = header(&request, "x-width")?.parse().map_err(|_| "x-width")?;
    let h: usize = header(&request, "x-height")?.parse().map_err(|_| "x-height")?;
    let InvokeBody::Raw(rgba) = request.body() else { return Err("raw body expected".into()) };
    if w == 0 || h == 0 || w > 4096 || h > 4096 || w % 2 == 1 || h % 2 == 1 || rgba.len() != w * h * 4 {
        return Err("bad frame".into());
    }
    let rgba = rgba.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let engine = app.state::<EngineSlot>().wait()?;
        if !engine.call_sends_video(id.clone()) {
            return Ok(false);
        }
        let yuv = YUVBuffer::from_rgb_source(RgbaSliceU8::new(&rgba, (w, h)));
        let au = {
            let mut l = links().lock().unwrap();
            let link = l.entry(id.clone()).or_insert(Link { encoder: None, decoder: None });
            if link.encoder.as_ref().is_none_or(|(_, ew, eh)| (*ew, *eh) != (w, h)) {
                let cfg = EncoderConfig::new()
                    .bitrate(BitRate::from_bps(BITRATE))
                    .max_frame_rate(FrameRate::from_hz(FPS))
                    .usage_type(UsageType::CameraVideoRealTime)
                    .rate_control_mode(RateControlMode::Bitrate)
                    .profile(Profile::Baseline)
                    .intra_frame_period(IntraFramePeriod::from_num_frames((FPS * 2.0) as u32))
                    .skip_frames(true);
                let enc = Encoder::with_api_config(OpenH264API::from_source(), cfg).map_err(|e| e.to_string())?;
                link.encoder = Some((enc, w, h));
            }
            let (enc, _, _) = link.encoder.as_mut().unwrap();
            enc.encode(&yuv).map_err(|e| e.to_string())?.to_vec()
        };
        if au.is_empty() {
            return Ok(true); // skipped by the rate control
        }
        if engine.call_video_send(id.clone(), au, (1_000_000.0 / FPS) as i64) {
            // The peer asked for a keyframe: the next frame is one.
            if let Some((enc, _, _)) = links().lock().unwrap().get_mut(&id).and_then(|l| l.encoder.as_mut()) {
                enc.force_intra_frame();
            }
        }
        Ok(true)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// The peer's newest picture: [width u32][height u32][rotation i32][RGBA], little-endian;
/// empty when no new frame came since the last ask.
#[tauri::command]
pub async fn call_video_frame(app: AppHandle, id: String) -> Result<Response, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let engine = app.state::<EngineSlot>().wait()?;
        let mut out = Vec::new();
        let mut l = links().lock().unwrap();
        let link = l.entry(id.clone()).or_insert(Link { encoder: None, decoder: None });
        // Every waiting frame goes through the decoder (each depends on the one before); only
        // the last picture is kept. A few at most: the engine drops what fell behind.
        for _ in 0..8 {
            let Some(au) = engine.call_video_receive(id.clone()) else { break };
            if link.decoder.is_none() {
                link.decoder = Some(Decoder::new().map_err(|e| e.to_string())?);
            }
            let dec = link.decoder.as_mut().unwrap();
            match dec.decode(&au) {
                Ok(Some(pic)) => {
                    let (w, h) = pic.dimensions();
                    out.clear();
                    out.extend_from_slice(&(w as u32).to_le_bytes());
                    out.extend_from_slice(&(h as u32).to_le_bytes());
                    out.extend_from_slice(&(engine.call_video_rotation(id.clone()) as i32).to_le_bytes());
                    let at = out.len();
                    out.resize(at + w * h * 4, 0);
                    pic.write_rgba8(&mut out[at..]);
                }
                Ok(None) => {}
                Err(e) => {
                    // A broken stream: start again from the peer's next keyframe.
                    log::debug!("video decode: {e}");
                    link.decoder = None;
                    engine.call_video_keyframe(id.clone());
                    break;
                }
            }
        }
        Ok(Response::new(out))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Camera frames through the encoder as set for calls, then back through the decoder, as
    /// the peer's would come: the picture keeps its size and roughly its colours.
    #[test]
    fn frames_go_through_and_back() {
        let (w, h) = (320usize, 240usize);
        let cfg = EncoderConfig::new()
            .bitrate(BitRate::from_bps(BITRATE))
            .max_frame_rate(FrameRate::from_hz(FPS))
            .usage_type(UsageType::CameraVideoRealTime)
            .rate_control_mode(RateControlMode::Bitrate)
            .profile(Profile::Baseline)
            .intra_frame_period(IntraFramePeriod::from_num_frames(30));
        let mut enc = Encoder::with_api_config(OpenH264API::from_source(), cfg).unwrap();
        let mut dec = Decoder::new().unwrap();
        let mut seen = 0;
        for i in 0..10u8 {
            let rgba: Vec<u8> = (0..w * h).flat_map(|_| [200, 40, i * 10, 255]).collect();
            let au = enc.encode(&YUVBuffer::from_rgb_source(RgbaSliceU8::new(&rgba, (w, h)))).unwrap().to_vec();
            assert_eq!(&au[..4], &[0, 0, 0, 1], "Annex-B start code");
            if let Some(pic) = dec.decode(&au).unwrap() {
                assert_eq!(pic.dimensions(), (w, h));
                let mut out = vec![0u8; w * h * 4];
                pic.write_rgba8(&mut out);
                let (r, g) = (out[0] as i32, out[1] as i32);
                assert!((r - 200).abs() < 20 && (g - 40).abs() < 20, "colour {r} {g}");
                seen += 1;
            }
        }
        assert!(seen >= 9, "decoded {seen} of 10");
    }
}
