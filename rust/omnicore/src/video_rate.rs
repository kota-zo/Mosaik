//! How much a call's camera sends, adapted to the path the call runs over.
//!
//! Ported from zapfast's `src/video_rate.rs` (https://github.com/crmne/zapfast),
//! MIT, Copyright (c) 2026 Carmine Paolino. Adapted: one picture size (the app captures one
//! portrait VGA picture at 15 frames a second, the cadence WhatsApp stamps), so zapfast's steps
//! of size and frame rate are left out and only the rate moves; the state is plain (the call's
//! slot holds it under its lock) instead of shared through atomics.
//!
//! The encoder used to run at one fixed 700 kbit/s, whatever the path between the two sides could
//! carry. A path that carries less turns the surplus into loss and into access units the relay
//! connection's send queue throws away, and every lost unit costs the peer's decoder its reference
//! chain until the next keyframe arrives: the stutter a fixed rate produces on a real network.
//!
//! This starts lower, lowers the rate when the peer reports loss or the send queue drops video,
//! raises it slowly while the peer reports a clean path, and caps it at the peer's own estimate
//! (REMB) and at what it says it receives.
//!
//! The rate chosen is what goes on the wire, and in a 1:1 call the library sends XOR forward error
//! correction beside the video: about one repair packet per eight video packets, one per four under
//! loss. So the encoder is given the rate less FEC's share, measured from what was sent.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// Below this a picture is not worth sending.
pub const MIN_BITRATE: u32 = 150_000;
/// Where a call starts: a clean VGA picture at 15 frames a second, under the old fixed rate.
pub const START_BITRATE: u32 = 450_000;
/// The most the picture is sent at: past it a 480x640 picture at 15 fps gains nothing visible.
pub const MAX_BITRATE: u32 = 1_000_000;

/// After a sign of congestion, how long before the rate may rise again.
const CONGESTION_HOLD: Duration = Duration::from_secs(3);
/// The rise for a clean report, and how often it may be applied.
const RISE: f64 = 1.08;
const RISE_EVERY: Duration = Duration::from_secs(1);
/// Where a rate that met loss is remembered as the path's limit: a little under it.
const LOSS_CEILING: f64 = 0.9;
/// The rise past that limit: a slow probe, since the path lost video there not long ago.
const PROBE_RISE: f64 = 1.02;
/// Reported loss above this is congestion; below `LOSS_CLEAN` the path is clean. Between the two
/// the rate is not cut, but it holds off rising as after congestion.
const LOSS_CONGESTED: f64 = 0.10;
const LOSS_CLEAN: f64 = 0.02;
/// What one round of send-queue drops costs the rate.
const DROP_CUT: f64 = 0.7;
/// How long a receiver estimate keeps capping the rate after the last one arrived.
const REMB_TTL: Duration = Duration::from_secs(10);
/// The bytes the peer must have received before what it says it receives is read: its rate starts
/// from nothing when the video does.
const RECEIVING_AFTER_BYTES: u32 = 500_000;
/// The share of what we sent that the peer must receive for the path to count as carrying it.
const RECEIVING_SHORT: f64 = 0.75;
/// How far back what we sent is measured, to set beside what the peer says it receives; at least
/// [`SENT_SPAN_MIN`] of it before anything is compared.
const SENT_SPAN: Duration = Duration::from_secs(3);
const SENT_SPAN_MIN: Duration = Duration::from_secs(1);
/// The share of what the peer receives that a path falling short is sent: a little under, so the
/// queue it built drains.
const RECEIVING_CAP: f64 = 0.9;
/// Our own audio streams the reports can name; a call has one, a renumbered one two.
const AUDIO_SSRC_MEMORY: usize = 4;
/// Round trip above the call's shortest that means a queue is filling on the path.
const QUEUE_DELAY: Duration = Duration::from_millis(250);
/// Round trip above the shortest at which the rate stops rising, short of cutting it.
const RISE_DELAY: Duration = Duration::from_millis(100);
/// What one queue-delay reading costs the rate, and how often it may.
const DELAY_CUT: f64 = 0.85;
const DELAY_CUT_EVERY: Duration = Duration::from_secs(1);
/// The least share of the rate the encoder is given. The library sends at most one FEC packet per
/// two video packets, a third of what goes out, so a measurement past that is noise.
const MIN_VIDEO_SHARE: f64 = 2.0 / 3.0;
/// The encoded video a measurement of FEC's share waits for. Until then the last share holds.
const FEC_MEASURE_BYTES: u64 = 32 * 1024;
/// Seconds between the NTP era (1900) and the Unix one.
const NTP_UNIX_OFFSET: u64 = 2_208_988_800;

/// The encoder's share of the rate a FEC configuration leaves before anything was measured: one
/// repair packet per `clean_group` video packets, about as large as they are.
pub fn configured_video_share(config: whatsapp_rust::voip::VideoFecConfig) -> f64 {
    if !config.enabled {
        return 1.0;
    }
    let group = f64::from(config.clean_group.clamp(2, 8));
    group / (group + 1.0)
}

/// Measures FEC's share of the video on the wire, from the call's running totals.
#[derive(Debug, Default)]
struct FecBudget {
    video: u64,
    fec: u64,
}

impl FecBudget {
    /// The encoder's share of the wire since the last measurement. `None` until enough video went
    /// out to tell, the interval then running on into the next reading.
    fn observe(&mut self, video_total: u64, fec_total: u64) -> Option<f64> {
        let video = video_total.saturating_sub(self.video);
        let fec = fec_total.saturating_sub(self.fec);
        if video < FEC_MEASURE_BYTES {
            return None;
        }
        self.video = video_total;
        self.fec = fec_total;
        let share = video as f64 / (video as f64 + fec as f64);
        Some(share.clamp(MIN_VIDEO_SHARE, 1.0))
    }
}

/// Why the rate moved, for the log.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Reason {
    Loss(f64),
    Clean,
    SendDrops,
    CaptureDrops,
    Estimate(u32),
    Receiving(u32),
    Delay(Duration),
}

/// A move of the rate, from one value to the next.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Change {
    pub from: u32,
    pub to: u32,
    pub reason: Reason,
}

/// The adaptation, driven by the peer's RTCP, the send queue and the frames we hand the call.
#[derive(Debug)]
pub struct RateControl {
    bitrate: u32,
    congested_at: Option<Instant>,
    raised_at: Option<Instant>,
    loss_ceiling: Option<u32>,
    estimate: Option<(u32, Instant)>,
    round_trip_floor: Option<Duration>,
    delay_cut_at: Option<Instant>,
    /// The video handed to the call so far, at each of the peer's recent reports of what it
    /// receives.
    sent: VecDeque<(Instant, u64)>,
    audio_ssrcs: Vec<u32>,
    fec: FecBudget,
    /// The encoded video handed to the call so far.
    sent_bytes: u64,
    /// Frames the call's queue could not take since the last check.
    queue_drops: u32,
    /// The encoder's share of the rate, the rest left to FEC.
    video_share: f64,
}

impl Default for RateControl {
    fn default() -> Self {
        Self::new()
    }
}

impl RateControl {
    pub fn new() -> Self {
        Self {
            bitrate: START_BITRATE,
            congested_at: None,
            raised_at: None,
            loss_ceiling: None,
            estimate: None,
            round_trip_floor: None,
            delay_cut_at: None,
            sent: VecDeque::new(),
            audio_ssrcs: Vec::new(),
            fec: FecBudget::default(),
            sent_bytes: 0,
            queue_drops: 0,
            video_share: configured_video_share(whatsapp_rust::voip::VideoFecConfig::default()),
        }
    }

    /// The rate on the wire.
    #[cfg(test)]
    pub fn bitrate(&self) -> u32 {
        self.bitrate
    }

    /// The bitrate the encoder runs at: the rate less what FEC takes on the wire.
    pub fn encoder_bitrate(&self) -> u32 {
        scale(self.bitrate, self.video_share)
    }

    /// An access unit of `bytes` was handed to the call.
    pub fn note_sent(&mut self, bytes: usize) {
        self.sent_bytes = self.sent_bytes.saturating_add(bytes as u64);
    }

    /// The call's queue was full and a frame was dropped.
    pub fn note_queue_drop(&mut self) {
        self.queue_drops = self.queue_drops.saturating_add(1);
    }

    /// The frames dropped that way since the last time this was asked.
    pub fn take_queue_drops(&mut self) -> u32 {
        std::mem::take(&mut self.queue_drops)
    }

    /// The FEC bytes the engine has sent so far in the call, read against the video handed to it.
    /// Returns the encoder's new share once measured.
    pub fn on_fec_sent(&mut self, fec_total: u64) -> Option<f64> {
        let share = self.fec.observe(self.sent_bytes, fec_total)?;
        self.video_share = share;
        Some(share)
    }

    /// One RTCP packet from the peer: its report blocks as `(ssrc, fraction lost)`, whether it
    /// names our audio and our video stream, and any receiver estimates (REMB) it carried.
    pub fn on_rtcp(
        &mut self,
        reports_audio: bool,
        reports_video: bool,
        blocks: &[(u32, u8)],
        estimates: &[u32],
        now: Instant,
    ) -> Option<Change> {
        let mut change = None;
        for &estimate in estimates {
            change = self.on_estimate(estimate, now).or(change);
        }
        if reports_audio && !reports_video {
            for &(ssrc, _) in blocks {
                if !self.audio_ssrcs.contains(&ssrc) {
                    if self.audio_ssrcs.len() == AUDIO_SSRC_MEMORY {
                        self.audio_ssrcs.remove(0);
                    }
                    self.audio_ssrcs.push(ssrc);
                }
            }
            return change;
        }
        if !reports_video || blocks.is_empty() {
            return change;
        }
        // The blocks that can be about our video: all of them, less the ones known to be audio;
        // the worst of them when that leaves nothing.
        let video = blocks
            .iter()
            .filter(|(ssrc, _)| !self.audio_ssrcs.contains(ssrc))
            .map(|&(_, lost)| lost)
            .max();
        let lost = video.or_else(|| blocks.iter().map(|&(_, lost)| lost).max())?;
        self.on_loss(lost, now).or(change)
    }

    /// The fraction of our video the peer lost since its last report, in RTCP's 1/256 units.
    pub fn on_loss(&mut self, fraction_lost: u8, now: Instant) -> Option<Change> {
        let loss = f64::from(fraction_lost) / 256.0;
        let before = self.bitrate;
        let reason = if loss > LOSS_CONGESTED {
            self.congested_at = Some(now);
            self.loss_ceiling = Some(scale(self.bitrate, LOSS_CEILING).max(MIN_BITRATE));
            self.bitrate = scale(self.bitrate, 1.0 - loss / 2.0);
            Reason::Loss(loss)
        } else if loss < LOSS_CLEAN && self.may_rise(now) {
            self.raised_at = Some(now);
            self.bitrate = self.risen(self.bitrate);
            Reason::Clean
        } else {
            if loss >= LOSS_CLEAN {
                self.congested_at = Some(now);
            }
            Reason::Loss(loss)
        };
        self.settle(now, before, reason)
    }

    /// The peer asked for a keyframe: the rate holds off rising for a while. Not cut.
    pub fn on_picture_lost(&mut self, now: Instant) {
        self.congested_at = Some(now);
    }

    /// A round trip measured from the peer's report on one of our sender reports: well above the
    /// call's shortest cuts the rate like loss would, somewhat above it keeps it from rising.
    pub fn on_round_trip(&mut self, round_trip: Duration, now: Instant) -> Option<Change> {
        let floor = self.round_trip_floor.map_or(round_trip, |floor| floor.min(round_trip));
        self.round_trip_floor = Some(floor);
        let queued = round_trip.saturating_sub(floor);
        if queued < RISE_DELAY {
            return None;
        }
        let before = self.bitrate;
        if queued < QUEUE_DELAY || self.delay_cut_at.is_some_and(|at| now.duration_since(at) < DELAY_CUT_EVERY) {
            self.congested_at = Some(now);
            return None;
        }
        self.delay_cut_at = Some(now);
        self.congested_at = Some(now);
        self.bitrate = scale(self.bitrate, DELAY_CUT);
        self.settle(now, before, Reason::Delay(queued))
    }

    /// The relay connection's send queue dropped video it could not take.
    pub fn on_send_drops(&mut self, now: Instant) -> Option<Change> {
        self.on_drops(now, Reason::SendDrops)
    }

    /// Our frames could not all be handed to the call, which is behind for the same reason.
    pub fn on_capture_drops(&mut self, now: Instant) -> Option<Change> {
        self.on_drops(now, Reason::CaptureDrops)
    }

    fn on_drops(&mut self, now: Instant, reason: Reason) -> Option<Change> {
        let before = self.bitrate;
        self.congested_at = Some(now);
        self.bitrate = scale(self.bitrate, DROP_CUT);
        self.settle(now, before, reason)
    }

    /// The peer's own estimate of what it can receive caps the rate while it is fresh.
    pub fn on_estimate(&mut self, bitrate: u32, now: Instant) -> Option<Change> {
        let before = self.bitrate;
        self.estimate = Some((bitrate, now));
        self.settle(now, before, Reason::Estimate(bitrate))
    }

    /// What the peer says it receives of our video caps the rate, like its estimate, once it falls
    /// well short of what we actually sent (never the rate: a calm picture comes out well under it).
    pub fn on_peer_receiving(&mut self, receiving: PeerReceiving, now: Instant) -> Option<Change> {
        let sent = self.sent_rate(now)?;
        if receiving.bytes <= RECEIVING_AFTER_BYTES
            || receiving.bitrate == 0
            || f64::from(receiving.bitrate) >= sent * RECEIVING_SHORT
        {
            return None;
        }
        let before = self.bitrate;
        self.estimate = Some((scale(receiving.bitrate, RECEIVING_CAP), now));
        self.settle(now, before, Reason::Receiving(receiving.bitrate))
    }

    /// The encoded video's bitrate over the last few seconds, once a second of it is known.
    fn sent_rate(&mut self, now: Instant) -> Option<f64> {
        self.sent.push_back((now, self.sent_bytes));
        while self.sent.get(1).is_some_and(|&(at, _)| now.duration_since(at) >= SENT_SPAN) {
            self.sent.pop_front();
        }
        let &(since, before) = self.sent.front()?;
        let span = now.duration_since(since);
        (span >= SENT_SPAN_MIN).then(|| (self.sent_bytes - before) as f64 * 8.0 / span.as_secs_f64())
    }

    /// The rate after one clean report: up by [`RISE`] to the loss ceiling, by [`PROBE_RISE`] past it.
    fn risen(&self, bitrate: u32) -> u32 {
        match self.loss_ceiling {
            Some(ceiling) if bitrate >= ceiling => scale(bitrate, PROBE_RISE),
            Some(ceiling) => scale(bitrate, RISE).min(ceiling.max(scale(bitrate, PROBE_RISE))),
            None => scale(bitrate, RISE),
        }
    }

    fn may_rise(&self, now: Instant) -> bool {
        self.congested_at.is_none_or(|at| now.duration_since(at) >= CONGESTION_HOLD)
            && self.raised_at.is_none_or(|at| now.duration_since(at) >= RISE_EVERY)
    }

    /// Keeps the rate between the floor and what it may be right now, and says what changed.
    fn settle(&mut self, now: Instant, before: u32, reason: Reason) -> Option<Change> {
        let mut ceiling = MAX_BITRATE;
        if let Some((estimate, at)) = self.estimate
            && now.duration_since(at) < REMB_TTL
        {
            ceiling = ceiling.min(estimate);
        }
        self.bitrate = self.bitrate.clamp(MIN_BITRATE, ceiling.max(MIN_BITRATE));
        (self.bitrate != before).then_some(Change { from: before, to: self.bitrate, reason })
    }
}

fn scale(bitrate: u32, factor: f64) -> u32 {
    (f64::from(bitrate) * factor).round().clamp(0.0, f64::from(u32::MAX)) as u32
}

/// The middle 32 bits of the NTP timestamp for `now`, the form RTCP's LSR field takes.
pub fn ntp_middle(now: std::time::SystemTime) -> u32 {
    let since = now.duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    let seconds = since.as_secs().wrapping_add(NTP_UNIX_OFFSET);
    let fraction = (u64::from(since.subsec_nanos()) << 32) / 1_000_000_000;
    (((seconds & 0xffff) << 16) | (fraction >> 16)) as u32
}

/// The round trip a report block measures (RFC 3550, 6.4.1), from its LSR and DLSR and `now`, all
/// in NTP's middle 32 bits. `None` before the peer has had a sender report, or when the clocks say
/// the report came back before it left.
pub fn round_trip(last_sender_report: u32, delay_since: u32, now: u32) -> Option<Duration> {
    if last_sender_report == 0 {
        return None;
    }
    let units = now.wrapping_sub(last_sender_report).wrapping_sub(delay_since);
    if units >= 0x8000_0000 {
        return None;
    }
    Some(Duration::from_micros(u64::from(units) * 1_000_000 / 65_536))
}

/// A receiver estimate (RTCP PSFB "REMB") from one feedback item's FCI, in bits per second.
pub fn remb_bitrate(fci: &[u8]) -> Option<u32> {
    if fci.get(..4)? != b"REMB" {
        return None;
    }
    let exponent = u32::from(*fci.get(5)? >> 2);
    let mantissa = (u64::from(fci[5] & 0x03) << 16) | (u64::from(*fci.get(6)?) << 8) | u64::from(*fci.get(7)?);
    Some(u32::try_from(mantissa << exponent.min(40)).unwrap_or(u32::MAX))
}

/// What the peer says it has received of our video, from the 24-byte WhatsApp extension it appends
/// to its report block on our video stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PeerReceiving {
    /// All the bytes received since the video started (word 0).
    pub bytes: u32,
    /// The rate it receives at now, in bits per second (word 5).
    pub bitrate: u32,
}

/// Reads [`PeerReceiving`] from a report block's profile extension. `None` under 24 bytes.
pub fn peer_receiving(extension: &[u8]) -> Option<PeerReceiving> {
    let word = |at: usize| {
        let bytes = extension.get(at * 4..at * 4 + 4)?;
        Some(u32::from_be_bytes(bytes.try_into().ok()?))
    };
    Some(PeerReceiving { bytes: word(0)?, bitrate: word(5)? })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_call_starts_under_the_old_fixed_rate_leaving_room_for_fec() {
        let control = RateControl::new();
        assert_eq!(control.bitrate(), START_BITRATE);
        assert!(START_BITRATE < 700_000);
        // The library's default: one repair packet per eight video packets.
        assert_eq!(control.encoder_bitrate(), scale(START_BITRATE, 8.0 / 9.0));
        assert_eq!(configured_video_share(whatsapp_rust::voip::VideoFecConfig::disabled()), 1.0);
    }

    #[test]
    fn loss_lowers_the_rate_down_to_the_floor() {
        let mut control = RateControl::new();
        let now = Instant::now();
        // A quarter lost: down by an eighth.
        let change = control.on_loss(64, now).expect("a change");
        assert!(matches!(change.reason, Reason::Loss(_)));
        assert_eq!(change.to, scale(START_BITRATE, 0.875));
        for step in 0..30 {
            control.on_loss(255, now + Duration::from_secs(1 + step));
        }
        assert_eq!(control.bitrate(), MIN_BITRATE);
    }

    #[test]
    fn a_few_percent_holds_the_rate_and_a_clean_path_raises_it_slowly() {
        let mut control = RateControl::new();
        let now = Instant::now();
        assert_eq!(control.on_loss(12, now), None, "5% is not cut");
        assert_eq!(control.on_loss(0, now + Duration::from_secs(1)), None, "nor followed by a rise for a while");
        let later = now + CONGESTION_HOLD;
        let change = control.on_loss(0, later).expect("a clean report raises the rate");
        assert_eq!(change.reason, Reason::Clean);
        assert_eq!(change.to, scale(START_BITRATE, RISE));
        assert_eq!(control.on_loss(0, later + Duration::from_millis(300)), None, "at most once a second");
        assert!(control.on_loss(4, later + Duration::from_secs(1)).is_some());
    }

    #[test]
    fn a_clean_call_climbs_to_the_top_and_stops_there() {
        let mut control = RateControl::new();
        let mut now = Instant::now();
        for _ in 0..60 {
            now += Duration::from_secs(1);
            control.on_loss(0, now);
        }
        assert_eq!(control.bitrate(), MAX_BITRATE);
    }

    #[test]
    fn after_loss_the_rate_climbs_quickly_to_under_where_it_was_lost_and_slowly_past_it() {
        let mut control = RateControl::new();
        let mut now = Instant::now();
        for _ in 0..60 {
            now += Duration::from_secs(1);
            control.on_loss(0, now);
        }
        let top = control.bitrate();
        now += Duration::from_secs(1);
        control.on_loss(64, now);
        let ceiling = scale(top, LOSS_CEILING);
        now += CONGESTION_HOLD;
        let mut seconds = 0;
        while control.bitrate() < ceiling {
            now += Duration::from_secs(1);
            seconds += 1;
            control.on_loss(0, now);
        }
        assert!(seconds <= 5, "back near the limit in {seconds} s");
        assert_eq!(control.bitrate(), ceiling, "and not past it in one step");
        now += Duration::from_secs(1);
        let change = control.on_loss(0, now).expect("still rises");
        assert_eq!(change.to, scale(ceiling, PROBE_RISE));
    }

    #[test]
    fn a_lost_picture_and_send_drops_hold_off_the_next_rise() {
        let mut control = RateControl::new();
        let now = Instant::now();
        control.on_picture_lost(now);
        assert_eq!(control.on_loss(0, now + Duration::from_secs(1)), None);
        assert_eq!(control.bitrate(), START_BITRATE);
        let mut control = RateControl::new();
        control.on_send_drops(now);
        assert_eq!(control.bitrate(), scale(START_BITRATE, DROP_CUT));
        assert_eq!(control.on_loss(0, now + Duration::from_secs(2)), None);
        assert!(control.on_loss(0, now + Duration::from_secs(3)).is_some());
        let before = control.bitrate();
        control.note_queue_drop();
        assert_eq!(control.take_queue_drops(), 1);
        assert_eq!(control.take_queue_drops(), 0);
        assert!(control.on_capture_drops(now + Duration::from_secs(4)).is_some_and(|c| c.to < before));
    }

    #[test]
    fn a_queue_on_the_path_cuts_the_rate_before_any_loss() {
        let mut control = RateControl::new();
        let now = Instant::now();
        let floor = Duration::from_millis(80);
        assert_eq!(control.on_round_trip(floor, now), None);
        assert_eq!(control.on_round_trip(floor + Duration::from_millis(60), now), None);
        let change = control.on_round_trip(floor + Duration::from_millis(400), now).expect("a cut");
        assert_eq!(change.reason, Reason::Delay(Duration::from_millis(400)));
        assert_eq!(change.to, scale(START_BITRATE, DELAY_CUT));
        assert_eq!(control.on_round_trip(floor + Duration::from_millis(400), now + Duration::from_millis(500)), None);
        assert!(control.on_round_trip(floor + Duration::from_millis(400), now + Duration::from_secs(1)).is_some());
    }

    #[test]
    fn the_peers_estimate_caps_the_rate_while_it_is_fresh() {
        let mut control = RateControl::new();
        let now = Instant::now();
        let change = control.on_estimate(300_000, now).expect("a cap");
        assert_eq!(change.to, 300_000);
        for s in 1..4 {
            control.on_loss(0, now + Duration::from_secs(3 * s) - Duration::from_millis(500));
        }
        assert_eq!(control.bitrate(), 300_000, "capped while fresh");
        assert!(control.on_loss(0, now + REMB_TTL + Duration::from_secs(20)).is_some(), "then free to rise");
    }

    #[test]
    fn the_peer_receiving_far_less_than_we_send_caps_the_rate() {
        let mut control = RateControl::new();
        let start = Instant::now();
        let receiving = |bytes, bitrate| PeerReceiving { bytes, bitrate };
        assert_eq!(control.on_peer_receiving(receiving(600_000, 100_000), start), None);
        // A second at 400 kbit/s.
        control.note_sent(50_000);
        let now = start + Duration::from_secs(1);
        assert_eq!(control.on_peer_receiving(receiving(RECEIVING_AFTER_BYTES, 100_000), now), None);
        assert_eq!(control.on_peer_receiving(receiving(600_000, 300_000), now), None, "three quarters is carried");
        let change = control.on_peer_receiving(receiving(600_000, 250_000), now).expect("a cap");
        assert_eq!(change.reason, Reason::Receiving(250_000));
        assert_eq!(change.to, 225_000);
    }

    #[test]
    fn the_encoder_gets_the_rate_less_the_fec_measured_on_the_wire() {
        let mut control = RateControl::new();
        control.note_sent(20_000);
        assert_eq!(control.on_fec_sent(4_000), None);
        control.note_sent(80_000);
        assert_eq!(control.on_fec_sent(25_000), Some(0.8));
        assert_eq!(control.encoder_bitrate(), scale(START_BITRATE, 0.8));
        // No FEC (a group call): the whole rate.
        control.note_sent(100_000);
        assert_eq!(control.on_fec_sent(25_000), Some(1.0));
        assert_eq!(control.encoder_bitrate(), START_BITRATE);
        // Never more than a third.
        control.note_sent(40_000);
        assert_eq!(control.on_fec_sent(200_000), Some(MIN_VIDEO_SHARE));
    }

    #[test]
    fn a_report_is_read_for_our_video_block() {
        let mut control = RateControl::new();
        let now = Instant::now();
        assert_eq!(control.on_rtcp(true, false, &[(7, 200)], &[], now), None);
        let change = control.on_rtcp(true, true, &[(7, 200), (9, 0)], &[], now).expect("clean video");
        assert_eq!(change.reason, Reason::Clean);
        let change = control.on_rtcp(false, true, &[(9, 128)], &[], now + Duration::from_secs(1)).expect("half lost");
        assert!(matches!(change.reason, Reason::Loss(_)));
        assert_eq!(control.on_rtcp(false, false, &[(5, 255)], &[], now + Duration::from_secs(2)), None);
    }

    #[test]
    fn rtcp_fields_are_read() {
        // RFC 3550's example: LSR 0xb705:2000, DLSR 5.25 s, arriving at 0xb710:8000.
        assert_eq!(round_trip(0xb705_2000, 0x0005_4000, 0xb710_8000), Some(Duration::from_micros(6_125_000)));
        assert_eq!(round_trip(0, 0, 0xb710_8000), None);
        assert_eq!(round_trip(0xb710_8000, 0x0001_0000, 0xb710_8000), None);
        assert_eq!(ntp_middle(std::time::UNIX_EPOCH), 0x7e80_0000);
        let fci = [b'R', b'E', b'M', b'B', 1, 4 << 2, 0x30, 0xD4, 0, 0, 0, 9];
        assert_eq!(remb_bitrate(&fci), Some(200_000));
        assert_eq!(remb_bitrate(b"REMB"), None);
        let mut ext = vec![0xee; 24];
        ext[..4].copy_from_slice(&1_234_567u32.to_be_bytes());
        ext[20..].copy_from_slice(&640_000u32.to_be_bytes());
        assert_eq!(peer_receiving(&ext), Some(PeerReceiving { bytes: 1_234_567, bitrate: 640_000 }));
        assert_eq!(peer_receiving(&ext[..23]), None);
    }
}
