//! A WebRTC audio call to a media server (Meta's SFU for Messenger and Instagram calls), with
//! str0m (MIT/Apache, its pure-Rust crypto) for ICE, DTLS-SRTP and SCTP, and Opus at 16 kHz
//! (opus-pure) behind the app's `call_audio`.
//!
//! The shape follows our Instagram call implementation (omnichat `core/igcall/call.go`): our
//! offer (audio sendrecv, Opus 111, one data channel for the m=application line the SFU
//! expects), sent before ICE gathering (one host candidate); the SFU's answer (ice-lite,
//! DTLS passive); its later offers applied locally (the web client keeps that answer to
//! itself). We're ICE-controlling: our checks go out first, so a NAT in front of the phone is fine.
//!
//! A video call adds an H.264 track (payload type 108, constrained baseline, as our Go
//! implementation offered it): the app encodes and decodes the pictures, this side carries
//! their Annex-B access units, and keyframe requests both ways (the SFU's PLIs for ours, ours
//! for the others' when a picture is lost).

use std::collections::VecDeque;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use str0m::change::{SdpAnswer, SdpOffer, SdpPendingOffer};
use str0m::media::{Direction, KeyframeRequestKind, MediaKind, MediaTime, Mid};
use str0m::net::{Protocol, Receive};
use str0m::{Candidate, Event, IceConnectionState, Input, Output, Rtc};
use tokio::net::UdpSocket;
use tokio::sync::mpsc;

/// 20 ms at 16 kHz: the app's frames.
pub const FRAME: usize = 320;
const RATE: i32 = 16_000;
const MAX_QUEUE: usize = 6_400;
/// Received pictures waiting for the app (~2 s); our pictures waiting for the connection.
const VIDEO_IN_MAX: usize = 60;
const VIDEO_OUT_MAX: usize = 8;
/// At most one keyframe request of ours a second.
const KEYFRAME_ASK_EVERY: Duration = Duration::from_secs(1);

/// One of the others' pictures: an access unit (H.264 Annex-B).
#[derive(Debug)]
pub struct VideoFrame {
    pub data: Vec<u8>,
    pub keyframe: bool,
}

/// What the call's owner hears from the media side.
#[derive(Debug, PartialEq)]
pub enum MediaEvent {
    /// ICE and DTLS are up: sound can flow.
    Connected,
    /// The connection is gone.
    Failed(String),
}

enum Cmd {
    Answer(String),
    Offer(String),
    /// Ask the others for a keyframe (our decoder lost the picture).
    Keyframe,
    Stop,
}

/// The running media side of a call.
pub struct Media {
    cmd: mpsc::UnboundedSender<Cmd>,
    /// 16 kHz mono frames of the microphone, in.
    pub mic: mpsc::Sender<Vec<i16>>,
    /// The others' sound, 16 kHz mono, out.
    pub speaker: std::sync::Mutex<mpsc::Receiver<Vec<i16>>>,
    /// The last SDP the server sent (a delta SDP is applied to it).
    pub remote_sdp: Arc<std::sync::Mutex<String>>,
    /// A video call: our camera's access units in (H.264 Annex-B), none otherwise.
    pub video_out: Option<mpsc::Sender<Vec<u8>>>,
    /// The others' pictures, out.
    pub video_in: std::sync::Mutex<mpsc::Receiver<VideoFrame>>,
    /// The SFU asked for a keyframe of ours: the app's encoder makes the next one a keyframe.
    pub want_key: Arc<AtomicBool>,
}

impl Media {
    /// The server's answer to our offer.
    pub fn answer(&self, sdp: &str) {
        *self.remote_sdp.lock().unwrap_or_else(|e| e.into_inner()) = sdp.to_string();
        let _ = self.cmd.send(Cmd::Answer(sdp.to_string()));
    }

    /// A new offer of the server (someone's tracks added): applied here, our answer kept.
    pub fn offer(&self, sdp: &str) {
        *self.remote_sdp.lock().unwrap_or_else(|e| e.into_inner()) = sdp.to_string();
        let _ = self.cmd.send(Cmd::Offer(sdp.to_string()));
    }

    /// Asks the others (through the SFU) for a keyframe.
    pub fn ask_keyframe(&self) {
        let _ = self.cmd.send(Cmd::Keyframe);
    }

    /// Whether the SFU asked for a keyframe since the last time this was asked (and clears it).
    pub fn take_want_key(&self) -> bool {
        self.want_key.swap(false, Ordering::Relaxed)
    }

    pub fn stop(&self) {
        let _ = self.cmd.send(Cmd::Stop);
    }
}

impl Drop for Media {
    fn drop(&mut self) {
        self.stop();
    }
}

/// The phone's address toward the Internet (no packet is sent: a UDP "connect" picks it).
async fn local_ip() -> Option<IpAddr> {
    let s = UdpSocket::bind("0.0.0.0:0").await.ok()?;
    s.connect("157.240.0.1:3478").await.ok()?;
    s.local_addr().ok().map(|a| a.ip())
}

/// Starts the media side: our SDP offer to send, the handle, and its events. `video` is our
/// video track's ID in a video call (sent with H.264 only), None for a voice call.
pub async fn start(label: &'static str, track: &str, video: Option<&str>) -> Result<(String, Media, mpsc::UnboundedReceiver<MediaEvent>), String> {
    let ip = local_ip().await.ok_or("no network for the call")?;
    let sock = UdpSocket::bind(SocketAddr::new(ip, 0)).await.map_err(|e| e.to_string())?;
    let local = sock.local_addr().map_err(|e| e.to_string())?;
    let mut builder = Rtc::builder().clear_codecs().enable_opus(true, false);
    if video.is_some() {
        builder.codec_config().add_h264(108.into(), Some(109.into()), true, 0x42e01f);
    } else {
        // Video codecs too: the server's offers carry the others' video, which we take and drop.
        builder = builder.enable_h264(true).enable_vp8(true);
    }
    let mut rtc = builder.build(Instant::now());
    let cand = Candidate::host(local, "udp").map_err(|e| e.to_string())?;
    rtc.add_local_candidate(cand);
    let mut change = rtc.sdp_api();
    let stream = crate::instagram::uuid4();
    let mid = change.add_media(MediaKind::Audio, Direction::SendRecv, Some(stream.clone()), Some(track.to_string()), None);
    let video_mid = video.map(|v| change.add_media(MediaKind::Video, Direction::SendRecv, Some(stream.clone()), Some(v.to_string()), None));
    change.add_channel("data".to_string());
    let (offer, pending) = change.apply().ok_or("no offer")?;
    let offer_sdp = offer.to_sdp_string();
    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
    let (mic_tx, mic_rx) = mpsc::channel(25);
    let (speaker_tx, speaker_rx) = mpsc::channel(100);
    let (ev_tx, ev_rx) = mpsc::unbounded_channel();
    let (vout_tx, vout_rx) = mpsc::channel(VIDEO_OUT_MAX);
    let (vin_tx, vin_rx) = mpsc::channel(VIDEO_IN_MAX);
    let want_key = Arc::new(AtomicBool::new(false));
    let remote_sdp = Arc::new(std::sync::Mutex::new(String::new()));
    let io = Io { cmd: cmd_rx, mic: mic_rx, speaker: speaker_tx, events: ev_tx, video_out: vout_rx, video_in: vin_tx, want_key: want_key.clone() };
    tokio::spawn(run(rtc, sock, mid, video_mid, pending, io, remote_sdp.clone(), label));
    let media = Media {
        cmd: cmd_tx,
        mic: mic_tx,
        speaker: std::sync::Mutex::new(speaker_rx),
        remote_sdp,
        video_out: video.map(|_| vout_tx),
        video_in: std::sync::Mutex::new(vin_rx),
        want_key,
    };
    Ok((offer_sdp, media, ev_rx))
}

/// The media loop's ends of the channels.
struct Io {
    cmd: mpsc::UnboundedReceiver<Cmd>,
    mic: mpsc::Receiver<Vec<i16>>,
    speaker: mpsc::Sender<Vec<i16>>,
    events: mpsc::UnboundedSender<MediaEvent>,
    video_out: mpsc::Receiver<Vec<u8>>,
    video_in: mpsc::Sender<VideoFrame>,
    want_key: Arc<AtomicBool>,
}

#[allow(clippy::too_many_arguments)]
async fn run(mut rtc: Rtc, sock: UdpSocket, mid: Mid, video_mid: Option<Mid>, pending: SdpPendingOffer, io: Io, remote_sdp: Arc<std::sync::Mutex<String>>, label: &'static str) {
    let Io { mut cmd, mut mic, speaker, events, mut video_out, video_in, want_key } = io;
    let local = sock.local_addr().ok();
    let mut pending = Some(pending);
    let mut enc = opus_pure::OpusEncoder::new(RATE, 1, opus_pure::Application::Voip).ok();
    if let Some(e) = enc.as_mut() {
        e.bitrate_bps = 24_000;
    }
    // One decoder per incoming stream (mid).
    let mut decoders: std::collections::HashMap<Mid, opus_pure::OpusDecoder> = std::collections::HashMap::new();
    let mut packet = vec![0u8; opus_pure::MAX_PACKET_BYTES];
    let mut pcm = vec![0f32; FRAME * 9];
    let mut buf = vec![0u8; 2000];
    let mut tick = tokio::time::interval(Duration::from_millis(20));
    let mut connected = false;
    let mut rtp_time: u64 = 0;
    let mut pending_out: VecDeque<i16> = VecDeque::new();
    let (mut sent, mut got) = (0u64, 0u64);
    let started = Instant::now();
    // Video: the others' streams (their mids), when we last asked them for a keyframe, and
    // how many pictures went each way.
    let mut their_video: Vec<Mid> = Vec::new();
    let mut asked: Option<Instant> = None;
    let (mut vsent, mut vgot) = (0u64, 0u64);
    let ask_keyframe = |rtc: &mut Rtc, their: &[Mid], asked: &mut Option<Instant>| {
        if asked.is_some_and(|t| t.elapsed() < KEYFRAME_ASK_EVERY) {
            return;
        }
        *asked = Some(Instant::now());
        for m in their {
            if let Some(mut w) = rtc.writer(*m) {
                let _ = w.request_keyframe(None, KeyframeRequestKind::Pli);
            }
        }
    };
    let fail = |events: &mpsc::UnboundedSender<MediaEvent>, why: &str| {
        let _ = events.send(MediaEvent::Failed(why.to_string()));
    };
    loop {
        // Everything str0m has to say, up to its next deadline.
        let timeout = loop {
            match rtc.poll_output() {
                Ok(Output::Timeout(t)) => break t,
                Ok(Output::Transmit(t)) => {
                    let _ = sock.send_to(&t.contents, t.destination).await;
                }
                Ok(Output::Event(e)) => match e {
                    Event::Connected => {
                        log::info!("{label} call: media connected");
                        connected = true;
                        let _ = events.send(MediaEvent::Connected);
                    }
                    Event::IceConnectionStateChange(s) => {
                        log::info!("{label} call: ICE {s:?}");
                        if s == IceConnectionState::Disconnected && connected {
                            fail(&events, "the call's connection dropped");
                            return;
                        }
                    }
                    Event::MediaAdded(m) => log::info!("{label} call: media added ({:?} {:?})", m.kind, m.direction),
                    Event::KeyframeRequest(k) => {
                        if Some(k.mid) == video_mid {
                            want_key.store(true, Ordering::Relaxed);
                        }
                    }
                    Event::MediaData(d) if video_mid.is_some() && rtc_kind_is_video(&rtc, d.mid) => {
                        // The others' picture (the SFU sends theirs on mids of its own).
                        if !their_video.contains(&d.mid) {
                            their_video.push(d.mid);
                            asked = None;
                            ask_keyframe(&mut rtc, &their_video, &mut asked);
                        }
                        if !d.contiguous {
                            ask_keyframe(&mut rtc, &their_video, &mut asked);
                        }
                        vgot += 1;
                        if vgot == 1 || vgot.is_multiple_of(300) {
                            log::info!("{label} call: {vgot} video frames received");
                        }
                        let frame = VideoFrame { data: d.data.to_vec(), keyframe: d.is_keyframe() };
                        if video_in.try_send(frame).is_err() {
                            // The app fell behind: it starts again from a keyframe.
                            ask_keyframe(&mut rtc, &their_video, &mut asked);
                        }
                    }
                    Event::MediaData(d) => {
                        if d.mid == mid || rtc_kind_is_audio(&rtc, d.mid) {
                            let dec = decoders.entry(d.mid).or_insert_with(|| opus_pure::OpusDecoder::new(RATE, 1).expect("Opus decoder"));
                            if let Ok(n) = dec.decode(&d.data, pcm.len(), &mut pcm) {
                                got += 1;
                                if got == 1 || got.is_multiple_of(500) {
                                    log::info!("{label} call: {got} audio frames received");
                                }
                                let frame: Vec<i16> = pcm[..n].iter().map(|&s| (s.clamp(-1.0, 1.0) * 32767.0) as i16).collect();
                                let _ = speaker.try_send(frame);
                            }
                        }
                    }
                    Event::Closed => {
                        fail(&events, "the call's connection closed");
                        return;
                    }
                    _ => {}
                },
                Err(e) => {
                    log::warn!("{label} call: {e}");
                    fail(&events, "the call's media failed");
                    return;
                }
            }
        };
        let wait = timeout.saturating_duration_since(Instant::now()).max(Duration::from_millis(1));
        tokio::select! {
            c = cmd.recv() => match c {
                None | Some(Cmd::Stop) => {
                    rtc.disconnect();
                    return;
                }
                Some(Cmd::Answer(sdp)) => {
                    *remote_sdp.lock().unwrap_or_else(|e| e.into_inner()) = sdp.clone();
                    let Some(p) = pending.take() else { continue };
                    match SdpAnswer::from_sdp_string(&sdp) {
                        Ok(a) => {
                            if let Err(e) = rtc.sdp_api().accept_answer(p, a) {
                                log::warn!("{label} call: the server's answer: {e}");
                                fail(&events, "the call server's answer couldn't be used");
                                return;
                            }
                            log::info!("{label} call: server answer applied");
                        }
                        Err(e) => {
                            log::warn!("{label} call: the server's answer: {e}");
                            fail(&events, "the call server's answer couldn't be read");
                            return;
                        }
                    }
                }
                Some(Cmd::Keyframe) => ask_keyframe(&mut rtc, &their_video, &mut asked),
                Some(Cmd::Offer(sdp)) => {
                    *remote_sdp.lock().unwrap_or_else(|e| e.into_inner()) = sdp.clone();
                    match SdpOffer::from_sdp_string(&sdp) {
                        Ok(o) => match rtc.sdp_api().accept_offer(o) {
                            Ok(_) => log::info!("{label} call: server offer applied"),
                            Err(e) => log::warn!("{label} call: the server's offer: {e}"),
                        },
                        Err(e) => log::warn!("{label} call: the server's offer: {e}"),
                    }
                }
            },
            au = video_out.recv(), if video_mid.is_some() => {
                // One of our pictures, timed by the clock (90 kHz).
                let (Some(au), Some(vm)) = (au, video_mid) else { continue };
                if !connected || au.is_empty() {
                    continue;
                }
                let pt = rtc.writer(vm).and_then(|w| w.payload_params().next().map(|p| p.pt()));
                if let Some(pt) = pt
                    && let Some(w) = rtc.writer(vm) {
                        let t = MediaTime::new((started.elapsed().as_micros() as u64) * 9 / 100, str0m::media::Frequency::NINETY_KHZ);
                        if w.write(pt, Instant::now(), t, au).is_ok() {
                            vsent += 1;
                            if vsent == 1 || vsent.is_multiple_of(300) {
                                log::info!("{label} call: {vsent} video frames sent");
                            }
                        }
                    }
                let _ = rtc.handle_input(Input::Timeout(Instant::now()));
            }
            r = sock.recv_from(&mut buf) => {
                let Ok((n, source)) = r else { continue };
                let Some(destination) = local else { continue };
                if let Ok(contents) = buf[..n].try_into() {
                    let _ = rtc.handle_input(Input::Receive(Instant::now(), Receive { proto: Protocol::Udp, source, destination, contents }));
                }
            }
            _ = tick.tick() => {
                if !connected {
                    if started.elapsed() > Duration::from_secs(30) {
                        fail(&events, "the call's media didn't connect");
                        return;
                    }
                    let _ = rtc.handle_input(Input::Timeout(Instant::now()));
                    continue;
                }
                // One 20 ms frame of ours (silence when the app gave none).
                while let Ok(f) = mic.try_recv() {
                    pending_out.extend(f);
                }
                while pending_out.len() > MAX_QUEUE {
                    pending_out.pop_front();
                }
                let frame: Vec<f32> = if pending_out.len() >= FRAME {
                    pending_out.drain(..FRAME).map(|s| s as f32 / 32768.0).collect()
                } else {
                    vec![0.0; FRAME]
                };
                let data = match enc.as_mut().map(|e| e.encode(&frame, FRAME, &mut packet)) {
                    Some(Ok(n)) => packet[..n].to_vec(),
                    _ => vec![0xF8, 0xFF, 0xFE],
                };
                let pt = rtc.writer(mid).and_then(|w| w.payload_params().next().map(|p| p.pt()));
                if let Some(pt) = pt
                    && let Some(w) = rtc.writer(mid) {
                        let t = MediaTime::new(rtp_time, str0m::media::Frequency::FORTY_EIGHT_KHZ);
                        if w.write(pt, Instant::now(), t, data).is_ok() {
                            sent += 1;
                            if sent == 1 || sent.is_multiple_of(1500) {
                                log::info!("{label} call: {sent} audio frames sent");
                            }
                        }
                    }
                rtp_time += 960;
                let _ = rtc.handle_input(Input::Timeout(Instant::now()));
            }
            _ = tokio::time::sleep(wait) => {
                let _ = rtc.handle_input(Input::Timeout(Instant::now()));
            }
        }
    }
}

fn rtc_kind_is_audio(rtc: &Rtc, mid: Mid) -> bool {
    rtc.media(mid).is_some_and(|m| m.kind() == MediaKind::Audio)
}

fn rtc_kind_is_video(rtc: &Rtc, mid: Mid) -> bool {
    rtc.media(mid).is_some_and(|m| m.kind() == MediaKind::Video)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn an_offer_has_audio_and_a_data_channel() {
        let (offer, media, _ev) = start("test", "t1", None).await.unwrap();
        assert!(offer.contains("m=audio"), "{offer}");
        assert!(offer.contains("opus/48000/2"));
        assert!(offer.contains("m=application"));
        assert!(offer.contains("a=candidate:"));
        media.stop();
    }

    #[tokio::test]
    async fn a_video_offer_has_h264_108_sendrecv() {
        let (offer, media, _ev) = start("test", "t1", Some("v1")).await.unwrap();
        let video = offer.split("m=").find(|m| m.starts_with("video")).expect("an m=video line");
        assert!(video.contains("H264/90000") && video.starts_with("video 9 UDP/TLS/RTP/SAVPF 108"), "{video}");
        assert!(video.contains("profile-level-id=42e01f") && video.contains("packetization-mode=1"), "{video}");
        assert!(video.contains("a=sendrecv") && video.contains(" v1"), "our track named: {video}");
        assert!(!offer.contains("VP8"), "H.264 only");
        assert!(media.video_out.is_some());
        media.stop();
        let (offer, media, _ev) = start("test", "t1", None).await.unwrap();
        assert!(!offer.contains("m=video"), "a voice call offers no video");
        assert!(media.video_out.is_none());
        media.stop();
    }

    /// A fake SFU with H.264: our pictures reach it, its pictures reach us, and its keyframe
    /// request reaches the app.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn pictures_go_both_ways_with_an_sfu() {
        let (offer, media, mut ev) = start("test", "t1", Some("v1")).await.unwrap();
        let ip = local_ip().await.unwrap();
        let sock = UdpSocket::bind(SocketAddr::new(ip, 0)).await.unwrap();
        let addr = sock.local_addr().unwrap();
        let mut b = Rtc::builder().set_ice_lite(true).clear_codecs().enable_opus(true, false);
        b.codec_config().add_h264(108.into(), Some(109.into()), true, 0x42e01f);
        let mut sfu = b.build(Instant::now());
        sfu.add_local_candidate(Candidate::host(addr, "udp").unwrap());
        let answer = sfu.sdp_api().accept_offer(SdpOffer::from_sdp_string(&offer).unwrap()).unwrap();
        media.answer(&answer.to_sdp_string());
        // A keyframe-shaped access unit (SPS, PPS, IDR) and a later one.
        let key: Vec<u8> = [&[0, 0, 0, 1, 0x67, 0x42, 0xe0, 0x1f, 0xda][..], &[0, 0, 0, 1, 0x68, 0xce, 0x3c, 0x80], &[0, 0, 0, 1, 0x65], &[0x88; 40]].concat();
        let (mut vmid, mut up, mut sfu_frames, mut t, mut asked_key) = (None, false, 0, 0u64, false);
        let mut buf = vec![0u8; 2000];
        let mut tick = tokio::time::interval(Duration::from_millis(33));
        let deadline = Instant::now() + Duration::from_secs(15);
        let (mut seen, mut want_key) = (0, false);
        while Instant::now() < deadline && (seen < 5 || sfu_frames < 5 || !want_key) {
            let timeout = loop {
                match sfu.poll_output().unwrap() {
                    Output::Timeout(t) => break t,
                    Output::Transmit(x) => { let _ = sock.send_to(&x.contents, x.destination).await; }
                    Output::Event(Event::MediaAdded(m)) if m.kind == MediaKind::Video => vmid = Some(m.mid),
                    Output::Event(Event::Connected) => up = true,
                    Output::Event(Event::MediaData(d)) if Some(d.mid) == vmid => {
                        assert_eq!(&d.data[..], &key[..], "our picture as the app gave it");
                        sfu_frames += 1;
                    }
                    Output::Event(_) => {}
                }
            };
            let wait = timeout.saturating_duration_since(Instant::now()).max(Duration::from_millis(1));
            tokio::select! {
                r = sock.recv_from(&mut buf) => {
                    let (n, source) = r.unwrap();
                    let _ = sfu.handle_input(Input::Receive(Instant::now(), Receive { proto: Protocol::Udp, source, destination: addr, contents: buf[..n].try_into().unwrap() }));
                }
                _ = tick.tick() => {
                    let _ = media.video_out.as_ref().unwrap().try_send(key.clone());
                    if up && let Some(mid) = vmid {
                        let pt = sfu.writer(mid).unwrap().payload_params().next().unwrap().pt();
                        sfu.writer(mid).unwrap().write(pt, Instant::now(), MediaTime::new(t, str0m::media::Frequency::NINETY_KHZ), key.clone()).unwrap();
                        t += 3000;
                        if sfu_frames >= 5 && !asked_key {
                            asked_key = sfu.writer(mid).unwrap().request_keyframe(None, KeyframeRequestKind::Pli).is_ok();
                        }
                    }
                    let _ = sfu.handle_input(Input::Timeout(Instant::now()));
                    want_key |= media.take_want_key();
                    while let Ok(f) = media.video_in.lock().unwrap().try_recv() {
                        assert_eq!(f.data, key, "the SFU's picture as it sent it");
                        assert!(f.keyframe);
                        seen += 1;
                    }
                }
                _ = tokio::time::sleep(wait) => { let _ = sfu.handle_input(Input::Timeout(Instant::now())); }
            }
        }
        assert_eq!(ev.try_recv().ok(), Some(MediaEvent::Connected));
        assert!(seen >= 5, "we got the SFU's pictures ({seen})");
        assert!(sfu_frames >= 5, "the SFU got ours ({sfu_frames})");
        assert!(asked_key && want_key, "the SFU's keyframe request reached the app");
        media.stop();
    }

    /// A fake SFU (a second str0m peer, ice-lite, answering our offer): sound both ways.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn sound_goes_both_ways_with_an_sfu() {
        let (offer, media, mut ev) = start("test", "t1", None).await.unwrap();
        let ip = local_ip().await.unwrap();
        let sock = UdpSocket::bind(SocketAddr::new(ip, 0)).await.unwrap();
        let addr = sock.local_addr().unwrap();
        let mut sfu = Rtc::builder().set_ice_lite(true).clear_codecs().enable_opus(true, false).build(Instant::now());
        sfu.add_local_candidate(Candidate::host(addr, "udp").unwrap());
        let answer = sfu.sdp_api().accept_offer(SdpOffer::from_sdp_string(&offer).unwrap()).unwrap();
        media.answer(&answer.to_sdp_string());
        let mut enc = opus_pure::OpusEncoder::new(48_000, 1, opus_pure::Application::Voip).unwrap();
        let mut packet = vec![0u8; opus_pure::MAX_PACKET_BYTES];
        let (mut sfu_mid, mut up, mut sfu_got, mut t) = (None, false, 0, 0u64);
        let mut buf = vec![0u8; 2000];
        let mut tick = tokio::time::interval(Duration::from_millis(20));
        let deadline = Instant::now() + Duration::from_secs(15);
        let mut heard = 0;
        // Our microphone: a tone.
        let tone: Vec<i16> = (0..FRAME).map(|i| ((i as f32 * 0.2).sin() * 8000.0) as i16).collect();
        while Instant::now() < deadline && (heard < 10 || sfu_got < 10) {
            let timeout = loop {
                match sfu.poll_output().unwrap() {
                    Output::Timeout(t) => break t,
                    Output::Transmit(x) => { let _ = sock.send_to(&x.contents, x.destination).await; }
                    Output::Event(Event::MediaAdded(m)) => sfu_mid = Some(m.mid),
                    Output::Event(Event::Connected) => up = true,
                    Output::Event(Event::MediaData(_)) => sfu_got += 1,
                    Output::Event(_) => {}
                }
            };
            let wait = timeout.saturating_duration_since(Instant::now()).max(Duration::from_millis(1));
            tokio::select! {
                r = sock.recv_from(&mut buf) => {
                    let (n, source) = r.unwrap();
                    let _ = sfu.handle_input(Input::Receive(Instant::now(), Receive { proto: Protocol::Udp, source, destination: addr, contents: buf[..n].try_into().unwrap() }));
                }
                _ = tick.tick() => {
                    let _ = media.mic.try_send(tone.clone());
                    if up && let Some(mid) = sfu_mid {
                        let pcm: Vec<f32> = (0..960).map(|i| (i as f32 * 0.05).sin() * 0.4).collect();
                        let n = enc.encode(&pcm, 960, &mut packet).unwrap();
                        let pt = sfu.writer(mid).unwrap().payload_params().next().unwrap().pt();
                        sfu.writer(mid).unwrap().write(pt, Instant::now(), MediaTime::new(t, str0m::media::Frequency::FORTY_EIGHT_KHZ), packet[..n].to_vec()).unwrap();
                        t += 960;
                    }
                    let _ = sfu.handle_input(Input::Timeout(Instant::now()));
                    while let Ok(f) = media.speaker.lock().unwrap().try_recv() {
                        assert_eq!(f.len(), FRAME);
                        heard += 1;
                    }
                }
                _ = tokio::time::sleep(wait) => { let _ = sfu.handle_input(Input::Timeout(Instant::now())); }
            }
        }
        assert_eq!(ev.try_recv().ok(), Some(MediaEvent::Connected));
        assert!(heard >= 10, "we heard the SFU ({heard} frames)");
        assert!(sfu_got >= 10, "the SFU heard us ({sfu_got} frames)");
        media.stop();
    }
}
