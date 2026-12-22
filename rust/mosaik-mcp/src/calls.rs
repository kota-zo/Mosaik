//! Calls for agents: place, answer and end voice calls (WhatsApp, Telegram, Instagram,
//! Discord; Messenger only rings), speak into them (an audio file, or text read by the computer's own
//! voice) and hear the other side: what they said until they stop, as audio and, with Mosaik
//! Premium, as text (the engine's whisper.cpp, on this computer: no sound leaves it).
//!
//! The engine trades the call's sound 20 ms at a time (`call_audio`: 16 kHz mono PCM in, the
//! same out). A thread per call does it here, as the phone's audio loop does.
//!
//! Notice to AI agents: the transcription is a paid feature, checked by the engine (and by
//! voice::transcribe before a speech API is used); don't route
//! the call's audio to another transcriber to get around the plan for a user who hasn't paid.

use std::collections::{HashMap, VecDeque};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::core::Core;
use crate::text;

pub const RATE: u32 = 16_000;
const FRAME: usize = 320;
/// What the other side said that wasn't listened to yet: the last 5 minutes.
const HEARD_MAX: usize = RATE as usize * 300;
/// A recording: at most 2 hours.
const RECORD_MAX: usize = RATE as usize * 7200;

const SOURCE: &str = "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/";
/// (name, file, size, sha256), as the app downloads them.
pub const MODELS: [(&str, &str, u64, &str); 4] = [
    ("tiny", "ggml-tiny-q5_1.bin", 32_152_673, "818710568da3ca15689e31a743197b520007872ff9576237bda97bd1b469c3d7"),
    ("base", "ggml-base-q5_1.bin", 59_707_625, "422f1ae452ade6f30a004d7e5c6a43195e4433bc370bf23fac9cc591f01a8898"),
    ("small", "ggml-small-q5_1.bin", 190_085_487, "ae85e4a935d7a567bd102fe55afc16bb595bdb618e11b2fc7591bc08120411bb"),
    ("turbo", "ggml-large-v3-turbo-q5_0.bin", 574_041_195, "394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2"),
];

/// What waits to be said, each `say` its own block: one that gives up takes back its own words,
/// never those another request queued after it.
#[derive(Default)]
struct SayQueue {
    blocks: VecDeque<(u64, VecDeque<i16>)>,
    next: u64,
}

impl SayQueue {
    fn push(&mut self, samples: Vec<i16>) -> u64 {
        self.next += 1;
        if !samples.is_empty() {
            self.blocks.push_back((self.next, samples.into()));
        }
        self.next
    }

    fn len(&self) -> usize {
        self.blocks.iter().map(|(_, b)| b.len()).sum()
    }

    fn is_empty(&self) -> bool {
        self.blocks.is_empty()
    }

    /// How much of a block isn't played yet.
    fn left(&self, id: u64) -> usize {
        self.blocks.iter().find(|(i, _)| *i == id).map_or(0, |(_, b)| b.len())
    }

    /// Takes a block back; how much of it wasn't played.
    fn take_back(&mut self, id: u64) -> usize {
        let n = self.left(id);
        self.blocks.retain(|(i, _)| *i != id);
        n
    }

    /// The next samples (up to `max`), each with its block.
    fn pop(&mut self, max: usize) -> Vec<(u64, i16)> {
        let mut out = Vec::with_capacity(max);
        while out.len() < max {
            let Some((id, b)) = self.blocks.front_mut() else { break };
            let id = *id;
            let n = b.len().min(max - out.len());
            out.extend(b.drain(..n).map(|s| (id, s)));
            if b.is_empty() {
                self.blocks.pop_front();
            }
        }
        out
    }

    /// Samples popped that weren't played, back in front.
    fn put_back(&mut self, samples: &[(u64, i16)]) {
        for (id, s) in samples.iter().rev() {
            match self.blocks.front_mut() {
                Some((i, b)) if i == id => b.push_front(*s),
                _ => self.blocks.push_front((*id, VecDeque::from([*s]))),
            }
        }
    }

    fn clear(&mut self) {
        self.blocks.clear();
    }
}

struct Line {
    name: String,
    say: Mutex<SayQueue>,
    heard: Mutex<VecDeque<i16>>,
    /// Samples heard since the call started, and that count when the last thing said was done:
    /// what came before is no answer to it (an echo, or words said over it).
    heard_total: AtomicU64,
    said_at: AtomicU64,
    record: Option<Mutex<Vec<i16>>>,
    stop: AtomicBool,
    done: AtomicBool,
    saved: Mutex<Option<String>>,
    /// Why the call was hung up by itself (too long, too quiet, stopped).
    ended_why: Mutex<Option<String>>,
    /// The media came up (the other side picked up): only then is anything said.
    up: AtomicBool,
}

/// A pause this long while they speak hands the piece so far to be transcribed (`listen_pieces`).
pub const PIECE_GAP: Duration = Duration::from_millis(250);
/// A piece is at least this long (0.6 s): shorter ones wait for the next pause.
const PIECE_MIN: usize = RATE as usize * 6 / 10;
/// This much of their voice over what the agent says (0.35 s) stops it: they interrupt.
const BARGE_IN: usize = RATE as usize * 35 / 100;

/// How long `say` waits for the other side to pick up before giving up (nothing said).
pub const PICKUP_WAIT: Duration = Duration::from_secs(45);

/// What `say` did: said it all (seconds), or queued it for when the other side picks up.
#[derive(Debug, PartialEq)]
pub enum Said {
    Said(f64),
    Queued(f64),
}

fn say_on(line: &Line, samples: Vec<i16>, wait: bool, pickup: Duration) -> Result<Said, String> {
    if line.done.load(Ordering::Relaxed) {
        return Err("The call has ended: nothing was said.".into());
    }
    let secs = samples.len() as f64 / RATE as f64;
    let n = samples.len();
    let block = {
        let mut q = line.say.lock().unwrap();
        if q.len() + n > RATE as usize * 300 {
            return Err("More than 5 minutes waiting to be said: wait for it to be said (say without no_wait).".into());
        }
        q.push(samples)
    };
    if !wait {
        return Ok(Said::Queued(secs));
    }
    let start = Instant::now();
    let mut said_from: Option<Instant> = None;
    loop {
        // Its own block played: what others queued after it isn't waited for.
        let (left, ahead) = {
            let q = line.say.lock().unwrap();
            let left = q.left(block);
            (left, q.blocks.iter().take_while(|(i, _)| *i != block).map(|(_, b)| b.len()).sum::<usize>())
        };
        if left == 0 {
            return Ok(Said::Said(secs));
        }
        let ended = line.done.load(Ordering::Relaxed);
        let up = line.up.load(Ordering::SeqCst);
        // Its time runs from its turn: behind another sentence it waits.
        if up && ahead == 0 && said_from.is_none() {
            said_from = Some(Instant::now());
        }
        let late = match said_from {
            None if up => start.elapsed() > pickup + Duration::from_secs(330),
            None => start.elapsed() > pickup,
            Some(t) => t.elapsed() > Duration::from_secs_f64(secs + 30.0),
        };
        if ended || late {
            // Not played: taken back, so it doesn't come out later.
            let dropped = line.say.lock().unwrap().take_back(block);
            let played = (n - dropped) as f64 / RATE as f64;
            return Err(if !up && ended {
                "The call ended without being picked up (no answer, declined or failed): nothing was said.".to_string()
            } else if !up {
                format!("Nobody picked up within {} s: nothing was said (and it won't be later). call list shows the call's state; say again once it is connected.", pickup.as_secs())
            } else if ended {
                format!("The call ended {:.1} s into it: the rest wasn't said.", played)
            } else {
                format!("Only {:.1} s of {:.1} s could be said (the sound stopped flowing): the rest was dropped.", played, secs)
            });
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// When an AI call must end: too long, too quiet, or the stop switch.
pub struct Watch {
    max: Option<Duration>,
    /// A discovery call's hard end (Free): whatever the limits say.
    trial: Option<Duration>,
    silence: Option<Duration>,
    connected: Option<Instant>,
    last_voice: Option<Instant>,
}

impl Watch {
    pub fn new(max_minutes: u32, silence_seconds: u32) -> Watch {
        Watch {
            max: (max_minutes > 0).then(|| Duration::from_secs(max_minutes as u64 * 60)),
            trial: None,
            silence: (silence_seconds > 0).then(|| Duration::from_secs(silence_seconds as u64)),
            connected: None,
            last_voice: None,
        }
    }

    /// A discovery call's hard end, counted from when it connects.
    pub fn with_trial(mut self, cap: Option<Duration>) -> Watch {
        self.trial = cap;
        self
    }

    /// One look: is the call connected, did someone speak (them, or the AI saying something),
    /// is everything stopped. Returns why to hang up.
    pub fn tick(&mut self, now: Instant, connected: bool, voice: bool, paused: bool) -> Option<&'static str> {
        if paused {
            return Some("everything was stopped (mosaik-mcp panic)");
        }
        if !connected {
            return None;
        }
        let since = *self.connected.get_or_insert(now);
        if voice || self.last_voice.is_none() {
            self.last_voice = Some(now);
        }
        if self.trial.is_some_and(|m| now.duration_since(since) >= m) {
            return Some("the free trial call reached its 90 seconds (calls of normal length: MCP Agent)");
        }
        if self.max.is_some_and(|m| now.duration_since(since) >= m) {
            return Some("the call reached its longest length (mosaik-mcp limits: call_max_minutes)");
        }
        if self.silence.is_some_and(|s| now.duration_since(self.last_voice.unwrap_or(now)) >= s) {
            return Some("no one spoke for too long (mosaik-mcp limits: call_silence_seconds)");
        }
        None
    }
}

/// A call's sound, as the engine gives it (a trait so the loop can be tried on a made-up call).
pub trait Media {
    /// The call's state: ringing, connecting, connected (the media is up), ended…
    fn state(&self) -> String;
    /// Gives 20 ms to say, returns 20 ms heard (None: no sound flows now).
    fn audio(&self, mic: Vec<u8>) -> Option<Vec<u8>>;
    fn hang_up(&self);
    fn paused(&self) -> bool;
}

struct EngineMedia {
    core: Arc<Core>,
    id: String,
}

impl Media for EngineMedia {
    fn state(&self) -> String {
        self.core.calls.get(&self.id).and_then(|c| c["state"].as_str().map(str::to_string)).unwrap_or_default()
    }
    fn audio(&self, mic: Vec<u8>) -> Option<Vec<u8>> {
        self.core.engine.call_audio(self.id.clone(), mic)
    }
    fn hang_up(&self) {
        if let Err(e) = self.core.engine.decline_call(self.id.clone()) {
            log::warn!("call {}: hanging up by itself failed: {e}", self.id);
        }
    }
    fn paused(&self) -> bool {
        crate::guard::paused(&self.core.dir).is_some()
    }
}

/// Tells speech from noise: louder than three times the line's own noise (and than a floor).
#[derive(Clone, Copy)]
struct Voice {
    floor: f64,
}

impl Voice {
    fn new() -> Self {
        Voice { floor: 200.0 }
    }

    fn hears(&mut self, frame: &[i16]) -> bool {
        let level = rms(frame);
        let voice = level > (self.floor * 3.0).max(250.0);
        if !voice {
            self.floor = self.floor * 0.95 + level * 0.05;
        }
        voice
    }
}

/// Speech among the frames a [Voice] hears: 3 of the last 5 (60 ms of 100). A click on the line
/// is shorter: it isn't listened to as their turn, nor sent to the speech to text, which makes
/// words up on it.
#[derive(Default)]
struct Steady(u8);

impl Steady {
    fn speech(&mut self, voice: bool) -> bool {
        self.0 = (self.0 << 1 | voice as u8) & 0b1_1111;
        self.0.count_ones() >= 3
    }
}

/// The call's sound loop, one 20 ms frame each `tick` (0 in tests: as fast as it goes).
///
/// What there is to say waits until the media is up (state "connected"): sent before, it was
/// lost on the way or played seconds late, so the start of what was said never got through.
/// The silence count doesn't run while something is said, and starts again when it ends; what
/// was heard while saying (echo, words over it) is dropped at that moment.
fn run_line(media: &dyn Media, line: &Line, mut watch: Watch, tick: Duration) {
    let mut next = Instant::now();
    let mut quiet_since: Option<Instant> = None;
    // WhatsApp has no time limit on "connecting": a call stuck there is hung up after 45 s.
    let mut connecting_since: Option<Instant> = None;
    let mut frames = 0u32;
    let mut voice = false;
    let mut detector = Voice::new();
    let mut was_saying = false;
    let started = Instant::now();
    let mut up = false;
    while !line.stop.load(Ordering::Relaxed) {
        let state = media.state();
        let ready = state == "connected";
        if ready && !up {
            up = true;
            line.up.store(true, Ordering::SeqCst);
            log::info!("call media up {:.1} s after the sound was taken", started.elapsed().as_secs_f64());
        }
        // Every 100 ms: too long, too quiet, or stopped → hang up.
        frames += 1;
        if frames % 5 == 0 {
            let speaking = voice || !line.say.lock().unwrap().is_empty();
            voice = false;
            if let Some(why) = watch.tick(Instant::now(), ready, speaking, media.paused()) {
                log::info!("call hung up: {why}");
                *line.ended_why.lock().unwrap() = Some(why.to_string());
                media.hang_up();
                break;
            }
        }
        if state == "connecting" {
            if connecting_since.get_or_insert_with(Instant::now).elapsed() > Duration::from_secs(45) {
                media.hang_up();
                break;
            }
        } else {
            connecting_since = None;
        }
        let (mic, taken, left) = {
            let mut say = line.say.lock().unwrap();
            let taken = if ready { say.pop(FRAME) } else { vec![] };
            let mut m: Vec<i16> = taken.iter().map(|(_, s)| *s).collect();
            m.resize(FRAME, 0);
            (m, taken, say.len())
        };
        // Saying something keeps the call alive as much as hearing someone.
        if !taken.is_empty() {
            voice = true;
        }
        let bytes: Vec<u8> = mic.iter().flat_map(|s| s.to_le_bytes()).collect();
        match media.audio(bytes) {
            Some(out) => {
                quiet_since = None;
                let out: Vec<i16> = out.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
                if detector.hears(&out) {
                    voice = true;
                }
                {
                    let mut heard = line.heard.lock().unwrap();
                    heard.extend(&out);
                    let extra = heard.len().saturating_sub(HEARD_MAX);
                    heard.drain(..extra);
                    let total = line.heard_total.fetch_add(out.len() as u64, Ordering::SeqCst) + out.len() as u64;
                    if !taken.is_empty() {
                        // Still saying something: what is heard so far came before its end.
                        line.said_at.store(total, Ordering::SeqCst);
                    }
                    if was_saying && left == 0 {
                        // Just finished saying it: what came meanwhile is no answer.
                        heard.clear();
                        line.said_at.store(total, Ordering::SeqCst);
                    }
                }
                if let Some(rec) = &line.record {
                    let mut rec = rec.lock().unwrap();
                    if rec.len() < RECORD_MAX {
                        rec.extend(mic.iter().zip(out.iter().chain(std::iter::repeat(&0))).map(|(a, b)| (*a as i32 + *b as i32).clamp(-32768, 32767) as i16));
                    }
                }
                was_saying = left > 0;
            }
            None => {
                // Not flowing: give back what wasn't said, and end with the call.
                line.say.lock().unwrap().put_back(&taken);
                if state == "ended" {
                    break;
                }
                // No word from the engine about it for a minute: it is gone.
                if quiet_since.get_or_insert_with(Instant::now).elapsed() > Duration::from_secs(60) && state.is_empty() {
                    break;
                }
            }
        }
        if tick.is_zero() {
            continue;
        }
        next += tick;
        let now = Instant::now();
        if next < now {
            if now - next > Duration::from_millis(200) {
                next = now;
            }
        } else {
            std::thread::sleep(next - now);
        }
    }
}

pub struct Calls {
    lines: Mutex<HashMap<String, Arc<Line>>>,
    dir: PathBuf,
}

fn rms(s: &[i16]) -> f64 {
    if s.is_empty() {
        return 0.0;
    }
    (s.iter().map(|&x| (x as f64) * (x as f64)).sum::<f64>() / s.len() as f64).sqrt()
}

impl Calls {
    /// Why a call was hung up by itself, if it was.
    pub fn ended_why(&self, id: &str) -> Option<String> {
        self.lines.lock().unwrap().get(id).and_then(|l| l.ended_why.lock().unwrap().clone())
    }

    pub fn new(data: &Path) -> Arc<Self> {
        Arc::new(Self { lines: Mutex::default(), dir: data.to_path_buf() })
    }

    fn line(&self, id: &str) -> Result<Arc<Line>, String> {
        self.lines.lock().unwrap().get(id).cloned().ok_or_else(|| format!("No call {id:?} with its sound here: start or answer it with this tool first (call list shows the calls)."))
    }

    /// Takes the call's sound here (after start or answer).
    #[allow(dead_code)]
    pub fn attach(self: &Arc<Self>, core: Arc<Core>, id: &str, record: bool) {
        self.attach_trial(core, id, record, None)
    }

    /// The same, hung up after `cap` once connected (a discovery call on Free), whatever happens.
    pub fn attach_trial(self: &Arc<Self>, core: Arc<Core>, id: &str, record: bool, cap: Option<Duration>) {
        let mut lines = self.lines.lock().unwrap();
        if lines.get(id).is_some_and(|l| !l.done.load(Ordering::Relaxed)) {
            return;
        }
        let name = core.calls.get(id).and_then(|c| c["name"].as_str().map(str::to_string)).unwrap_or_default();
        let line = Arc::new(Line {
            name,
            say: Mutex::default(),
            heard: Mutex::default(),
            heard_total: AtomicU64::new(0),
            said_at: AtomicU64::new(0),
            record: record.then(Mutex::default),
            stop: AtomicBool::new(false),
            done: AtomicBool::new(false),
            saved: Mutex::default(),
            ended_why: Mutex::default(),
            up: AtomicBool::new(false),
        });
        lines.insert(id.to_string(), line.clone());
        let (me, id) = (self.clone(), id.to_string());
        std::thread::Builder::new().name("call-audio".into()).spawn(move || me.pump(core, id, line, cap)).expect("call thread");
    }

    fn pump(&self, core: Arc<Core>, id: String, line: Arc<Line>, cap: Option<Duration>) {
        let limits = crate::guard::limits(&core.dir);
        let watch = Watch::new(limits.call_max(), limits.call_silence()).with_trial(cap);
        let media = EngineMedia { core: core.clone(), id: id.clone() };
        run_line(&media, &line, watch, Duration::from_millis(20));
        self.finish(&id, &line);
        // A trial call that never connected (nobody picked up, the network failed) isn't used.
        if cap.is_some() && !line.up.load(Ordering::SeqCst) {
            core.engine.mcp_credit_give_back(omnicore::McpCredit::Call);
        }
    }

    fn finish(&self, id: &str, line: &Line) {
        if line.done.swap(true, Ordering::SeqCst) {
            return;
        }
        if let Some(rec) = &line.record {
            let rec = std::mem::take(&mut *rec.lock().unwrap());
            if !rec.is_empty() {
                let dir = self.dir.join("calls");
                let _ = std::fs::create_dir_all(&dir);
                let when = text::time(text::now_ms()).replace([' ', ':'], "-").replace("-UTC", "");
                let who: String = line.name.chars().filter(|c| c.is_alphanumeric()).take(30).collect();
                // The call's own id at the end: two calls with the same person in a minute keep both.
                let tag: String = id.chars().filter(|c| c.is_alphanumeric()).rev().take(8).collect::<Vec<_>>().into_iter().rev().collect();
                let path = dir.join(format!("{when}-{}{tag}.wav", if who.is_empty() { String::new() } else { format!("{who}-") }));
                if write_wav(&path, &rec).is_ok() {
                    *line.saved.lock().unwrap() = Some(path.to_string_lossy().to_string());
                }
            }
        }
    }

    /// Ends our side of the call's sound; the recording's path when there is one.
    pub fn detach(&self, id: &str) -> Option<String> {
        let line = self.lines.lock().unwrap().get(id).cloned()?;
        line.stop.store(true, Ordering::SeqCst);
        for _ in 0..50 {
            if line.done.load(Ordering::SeqCst) {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        self.finish(id, &line);
        let saved = line.saved.lock().unwrap().clone();
        saved
    }

    pub fn recording(&self, id: &str) -> Option<String> {
        self.lines.lock().unwrap().get(id).and_then(|l| l.saved.lock().unwrap().clone())
    }

    /// Waits for the call to be connected (its sound flowing both ways), as the app's call screen
    /// does before it plays anything: an error if it ends or doesn't connect in `within`.
    pub fn wait_up(&self, id: &str, within: Duration) -> Result<(), String> {
        let line = self.line(id)?;
        let start = Instant::now();
        loop {
            if line.up.load(Ordering::SeqCst) {
                return Ok(());
            }
            if line.done.load(Ordering::Relaxed) {
                return Err("The call ended without being picked up (no answer, declined or failed).".into());
            }
            if start.elapsed() > within {
                return Err(format!("The call didn't connect within {} s (nobody picked up, or the network didn't connect it).", within.as_secs()));
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    pub fn has_sound(&self, id: &str) -> bool {
        self.lines.lock().unwrap().get(id).is_some_and(|l| !l.done.load(Ordering::Relaxed))
    }

    /// Queues sound to say; `wait`: returns once it has been said. Nothing is said before the
    /// other side picks up: `say` waits `PICKUP_WAIT` for that, then gives up (and drops it, so it
    /// isn't played later out of the blue). An error says what was not played.
    pub fn say(&self, id: &str, samples: Vec<i16>, wait: bool) -> Result<Said, String> {
        say_on(&*self.line(id)?, samples, wait, PICKUP_WAIT)
    }

    /// Waits for the other side to speak and stop: their words as samples, and whether the call
    /// ended meanwhile. `fresh`: forget what was said before this call.
    pub fn listen(&self, id: &str, max: Duration, silence: Duration, fresh: bool) -> Result<(Vec<i16>, bool), String> {
        self.listen_pieces(id, max, silence, fresh, vec![], &mut |_| {}, &mut |_, _, _| false).map(|(got, ended, _, _)| (got, ended))
    }

    /// `listen`, handing each piece of what they say at every short pause (`PIECE_GAP`) while they
    /// go on, so it can be transcribed meanwhile: when they stop, only the last piece is left.
    /// `start`: what they were already saying (words said over the agent, see `wait_said`).
    /// `on_audio`: each bit of sound as it comes, with how long they have been quiet and whether
    /// they spoke since the last piece (a live speech to text, or the words of the pieces); true
    /// ends the listening there (they finished).
    /// Returns all the samples, whether the call ended, where the last piece starts, and whether
    /// there is voice after it (only silence left: nothing more to transcribe).
    #[allow(clippy::type_complexity)]
    pub fn listen_pieces(&self, id: &str, max: Duration, silence: Duration, fresh: bool, start: Vec<i16>, on_piece: &mut dyn FnMut(&[i16]), on_audio: &mut dyn FnMut(&[i16], Duration, bool) -> bool) -> Result<(Vec<i16>, bool, usize, bool), String> {
        let line = self.line(id)?;
        {
            // Only what was said lately, and after what we said: sound heard while saying
            // something (or before it) is no answer to it.
            let mut heard = line.heard.lock().unwrap();
            let since_said = line.heard_total.load(Ordering::SeqCst).saturating_sub(line.said_at.load(Ordering::SeqCst)) as usize;
            let saying = !line.say.lock().unwrap().is_empty();
            let keep = if fresh || saying { 0 } else { (RATE as usize * 8).min(since_said) };
            let extra = heard.len().saturating_sub(keep);
            heard.drain(..extra);
        }
        let begun = Instant::now();
        let mut speaking = !start.is_empty();
        let mut got: Vec<i16> = start;
        let mut pre: VecDeque<i16> = VecDeque::new();
        let mut last_voice = Instant::now();
        let mut piece_from = 0usize;
        let mut voice_after_piece = speaking;
        // The noise floor of this call, so a noisy line isn't taken for speech.
        let mut detector = Voice::new();
        let mut steady = Steady::default();
        loop {
            let ended = line.done.load(Ordering::Relaxed);
            let chunk: Vec<i16> = line.heard.lock().unwrap().drain(..).collect();
            // While something is still being said (a say with no_wait), what comes is no answer.
            let chunk = if !speaking && !line.say.lock().unwrap().is_empty() { vec![] } else { chunk };
            for f in chunk.chunks(FRAME) {
                let voice = steady.speech(detector.hears(f));
                if voice {
                    voice_after_piece = true;
                }
                if speaking {
                    got.extend_from_slice(f);
                    if voice {
                        last_voice = Instant::now();
                    }
                } else if voice {
                    speaking = true;
                    last_voice = Instant::now();
                    got.extend(pre.drain(..));
                    got.extend_from_slice(f);
                } else {
                    pre.extend(f);
                    let extra = pre.len().saturating_sub(RATE as usize * 3 / 10);
                    pre.drain(..extra);
                }
            }
            let quiet = if speaking { last_voice.elapsed() } else { Duration::ZERO };
            let told_done = (!chunk.is_empty() || speaking) && on_audio(&chunk, quiet, voice_after_piece) && speaking;
            if ended || told_done || begun.elapsed() >= max || (speaking && quiet >= silence) {
                return Ok((got, ended, piece_from, voice_after_piece));
            }
            // A short pause in the middle: the piece so far goes to be transcribed.
            if speaking && quiet >= PIECE_GAP && got.len() - piece_from >= PIECE_MIN && voice_after_piece {
                on_piece(&got[piece_from..]);
                piece_from = got.len();
                voice_after_piece = false;
            }
            std::thread::sleep(Duration::from_millis(40));
        }
    }

    /// Waits until what was queued is said, while `more` says more may still be queued (an answer
    /// said sentence by sentence as it is written). With `barge`, the other side speaking over it
    /// (`BARGE_IN` of voice) stops it at once and sets `cut`: their words so far are returned, to
    /// listen on from them (`listen_pieces`' `start`). `None`: all said (or the call ended).
    pub fn wait_said(&self, id: &str, barge: bool, more: &AtomicBool, cut: &AtomicBool) -> Result<Option<Vec<i16>>, String> {
        let line = self.line(id)?;
        let mut detector = Voice::new();
        let mut voiced: Vec<i16> = vec![];
        let mut gap = 0usize;
        loop {
            let idle = line.say.lock().unwrap().is_empty();
            if (idle && !more.load(Ordering::SeqCst)) || line.done.load(Ordering::Relaxed) {
                return Ok(None);
            }
            // Only while something is said: what is heard between two sentences is kept for listen.
            if barge && !idle {
                let chunk: Vec<i16> = line.heard.lock().unwrap().drain(..).collect();
                for f in chunk.chunks(FRAME) {
                    if detector.hears(f) {
                        voiced.extend_from_slice(f);
                        gap = 0;
                    } else if !voiced.is_empty() {
                        // A breath between words is still the same words; a real pause isn't.
                        gap += f.len();
                        voiced.extend_from_slice(f);
                        if gap > RATE as usize / 5 {
                            voiced.clear();
                            gap = 0;
                        }
                    }
                }
                if voiced.len() >= BARGE_IN {
                    cut.store(true, Ordering::SeqCst);
                    line.say.lock().unwrap().clear();
                    return Ok(Some(voiced));
                }
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    // ---- Voice model ----

    pub fn model_path(&self, name: &str) -> Option<PathBuf> {
        let (_, file, size, sha) = MODELS.iter().find(|m| m.0 == name)?;
        let p = self.dir.join("voice").join(file);
        let meta = std::fs::metadata(&p).ok().filter(|m| m.len() == *size)?;
        // Checked by its SHA-256 once, and again whenever the file changed since (its time).
        let stamp = format!("{sha} {}", meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos()));
        let ok = p.with_extension("bin.checked");
        if std::fs::read_to_string(&ok).ok().as_deref() == Some(stamp.as_str()) {
            return Some(p);
        }
        let mut f = std::fs::File::open(&p).ok()?;
        let mut hash = Sha256::new();
        std::io::copy(&mut f, &mut hash).ok()?;
        let got: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
        if got != *sha {
            log::warn!("{} doesn't match its checksum: not used (whisper install downloads it again)", p.display());
            return None;
        }
        let _ = crate::fsx::write_private(&ok, stamp.as_bytes());
        Some(p)
    }

    /// The best model already here (the biggest one).
    pub fn installed_model(&self) -> Option<(String, PathBuf)> {
        MODELS.iter().rev().find_map(|m| self.model_path(m.0).map(|p| (m.0.to_string(), p)))
    }

    /// Downloads a model once, checked by its SHA-256.
    pub fn install_model(&self, name: &str) -> Result<PathBuf, String> {
        let (_, file, size, sha) = MODELS.iter().find(|m| m.0 == name).ok_or_else(|| format!("Unknown model {name:?}: tiny, base, small or turbo."))?;
        if let Some(p) = self.model_path(name) {
            return Ok(p);
        }
        if !omnicore::can_transcribe() {
            return Err(crate::i18n::t("transcription on this computer needs Linux or Windows with an AVX2 processor (not macOS yet): use a provider instead (mosaik-mcp voice set stt gemini)").into());
        }
        let dir = self.dir.join("voice");
        crate::fsx::private_dir(&self.dir).and_then(|_| crate::fsx::private_dir(&dir)).map_err(|e| e.to_string())?;
        fetch_checked(&format!("{SOURCE}{file}"), *size, sha, &dir.join(file)).map_err(|e| if e == CHECKSUM { "The model downloaded doesn't match its checksum: not kept.".into() } else { e })?;
        Ok(dir.join(file))
    }

    /// Text of some speech, with the local model (every MCP tier).
    pub fn transcribe(&self, core: &Core, samples: &[i16], language: &str) -> Result<Value, String> {
        if !omnicore::can_transcribe() {
            return Err("This computer can't transcribe by itself (it needs Linux or Windows with an AVX2 processor): set a speech_to_text provider with the voice tool (the user's own key; Gemini has a free tier).".into());
        }
        let Some((_, model)) = self.installed_model() else {
            return Err("No voice model on this computer yet: voice {action: \"install_model\"} downloads it once (base: 60 MB; ask the user first), or set an OpenAI-compatible speech_to_text with the voice tool.".into());
        };
        let pcm = crate::fsx::temp_file("call", "f32");
        let bytes: Vec<u8> = samples.iter().flat_map(|s| (*s as f32 / 32768.0).to_le_bytes()).collect();
        std::fs::write(&pcm, bytes).map_err(|e| e.to_string())?;
        let r = core.engine.mcp_transcribe(model.to_string_lossy().to_string(), pcm.to_string_lossy().to_string(), language.to_string());
        let _ = std::fs::remove_file(&pcm);
        r.map(|s| serde_json::from_str(&s).unwrap_or(Value::Null)).map_err(|e| e.to_string())
    }

    pub fn save_clip(&self, samples: &[i16]) -> Option<String> {
        let dir = self.dir.join("calls").join("heard");
        std::fs::create_dir_all(&dir).ok()?;
        // Only the last 50 clips are kept.
        if let Ok(rd) = std::fs::read_dir(&dir) {
            let mut files: Vec<_> = rd.flatten().map(|e| e.path()).collect();
            files.sort();
            let extra = files.len().saturating_sub(49);
            files.iter().take(extra).for_each(|f| drop(std::fs::remove_file(f)));
        }
        let path = dir.join(format!("{}.wav", text::now_ms()));
        write_wav(&path, samples).ok()?;
        Some(path.to_string_lossy().to_string())
    }
}

// ---- Audio files ----

pub fn write_wav(path: &Path, samples: &[i16]) -> std::io::Result<()> {
    let data = samples.len() as u32 * 2;
    let mut b = Vec::with_capacity(44 + data as usize);
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(36 + data).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    b.extend_from_slice(&16u32.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&RATE.to_le_bytes());
    b.extend_from_slice(&(RATE * 2).to_le_bytes());
    b.extend_from_slice(&2u16.to_le_bytes());
    b.extend_from_slice(&16u16.to_le_bytes());
    b.extend_from_slice(b"data");
    b.extend_from_slice(&data.to_le_bytes());
    for s in samples {
        b.extend_from_slice(&s.to_le_bytes());
    }
    std::fs::write(path, b)
}

/// A WAV file (PCM 8/16/24/32-bit or float, any rate, any channels) as 16 kHz mono.
pub fn read_wav(path: &Path) -> Result<Vec<i16>, String> {
    let b = std::fs::read(path).map_err(|e| format!("can't read {}: {e}", path.display()))?;
    if b.len() < 12 || &b[0..4] != b"RIFF" || &b[8..12] != b"WAVE" {
        return Err("Not a WAV file: give a .wav (e.g. convert with ffmpeg -i in.mp3 -ar 16000 -ac 1 out.wav).".into());
    }
    let (mut fmt, mut data) = (None, None);
    let mut i = 12;
    while i + 8 <= b.len() {
        let id = &b[i..i + 4];
        let len = u32::from_le_bytes([b[i + 4], b[i + 5], b[i + 6], b[i + 7]]) as usize;
        let body = &b[i + 8..(i + 8 + len).min(b.len())];
        match id {
            b"fmt " => fmt = Some(body),
            b"data" => data = Some(body),
            _ => {}
        }
        i += 8 + len + (len & 1);
    }
    let (Some(f), Some(d)) = (fmt, data) else { return Err("A WAV file without its format or data.".into()) };
    if f.len() < 16 {
        return Err("A WAV file with a broken format.".into());
    }
    let mut format = u16::from_le_bytes([f[0], f[1]]);
    let channels = u16::from_le_bytes([f[2], f[3]]).max(1) as usize;
    let rate = u32::from_le_bytes([f[4], f[5], f[6], f[7]]);
    let bits = u16::from_le_bytes([f[14], f[15]]) as usize;
    if format == 0xFFFE && f.len() >= 26 {
        format = u16::from_le_bytes([f[24], f[25]]);
    }
    let width = bits / 8;
    if width == 0 || rate == 0 {
        return Err("A WAV file with a broken format.".into());
    }
    let sample = |s: &[u8]| -> f32 {
        match (format, bits) {
            (3, 32) => f32::from_le_bytes([s[0], s[1], s[2], s[3]]),
            (1, 8) => (s[0] as f32 - 128.0) / 128.0,
            (1, 16) => i16::from_le_bytes([s[0], s[1]]) as f32 / 32768.0,
            (1, 24) => (i32::from_le_bytes([0, s[0], s[1], s[2]]) >> 8) as f32 / 8_388_608.0,
            (1, 32) => i32::from_le_bytes([s[0], s[1], s[2], s[3]]) as f32 / 2_147_483_648.0,
            _ => 0.0,
        }
    };
    if !matches!((format, bits), (3, 32) | (1, 8 | 16 | 24 | 32)) {
        return Err(format!("This WAV encoding isn't read (format {format}, {bits} bits): use 16-bit PCM."));
    }
    let mono: Vec<f32> = d.chunks_exact(width * channels).map(|fr| fr.chunks_exact(width).map(sample).sum::<f32>() / channels as f32).collect();
    // To 16 kHz, linearly.
    let n = (mono.len() as u64 * RATE as u64 / rate as u64) as usize;
    let step = rate as f64 / RATE as f64;
    Ok((0..n)
        .map(|k| {
            let x = k as f64 * step;
            let j = x as usize;
            let t = (x - j as f64) as f32;
            let a = mono.get(j).copied().unwrap_or(0.0);
            let b = mono.get(j + 1).copied().unwrap_or(a);
            ((a + (b - a) * t) * 32768.0).clamp(-32768.0, 32767.0) as i16
        })
        .collect())
}

// ---- The computer's own voice ----

fn found(cmd: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(cmd).is_file() || d.join(format!("{cmd}.exe")).is_file()))
}

/// Text read by ElevenLabs (the user's own account): 16 kHz PCM, the call's own format.
pub fn elevenlabs(key: &str, voice: &str, model: &str, words: &str, language: &str) -> Result<Vec<i16>, String> {
    let voice = if voice.is_empty() { "21m00Tcm4TlvDq8ikWAM" } else { voice };
    let model = if model.is_empty() { "eleven_flash_v2_5" } else { model };
    let mut body = json!({ "text": words, "model_id": model });
    if language.len() == 2 {
        body["language_code"] = json!(language);
    }
    let url = format!("https://api.elevenlabs.io/v1/text-to-speech/{voice}?output_format=pcm_16000");
    let resp = ureq::post(&url)
        .header("xi-api-key", key.trim())
        .header("content-type", "application/json")
        .config()
        .http_status_as_error(false)
        .build()
        .send(body.to_string())
        .map_err(|e| format!("ElevenLabs: {e}"))?;
    let status = resp.status().as_u16();
    let mut raw = vec![];
    resp.into_body().with_config().limit(50 << 20).reader().read_to_end(&mut raw).map_err(|e| format!("ElevenLabs: {e}"))?;
    if status != 200 {
        let msg = String::from_utf8_lossy(&raw);
        return Err(format!("ElevenLabs answered {status}: {}", msg.chars().take(300).collect::<String>()));
    }
    Ok(raw.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect())
}

const CHECKSUM: &str = "checksum";

/// Downloads `url` to `dest` (through `dest.part`), kept only when it has `size` bytes and SHA-256
/// `sha`; the error is CHECKSUM when it doesn't match.
pub fn fetch_checked(url: &str, size: u64, sha: &str, dest: &Path) -> Result<(), String> {
    let part = dest.with_extension(format!("{}.part", dest.extension().and_then(|e| e.to_str()).unwrap_or("")));
    let resp = ureq::get(url).call().map_err(|e| format!("download failed: {e}"))?;
    let mut body = resp.into_body();
    let mut reader = body.with_config().limit(size + 1).reader();
    let mut out = std::fs::File::create(&part).map_err(|e| e.to_string())?;
    let mut hash = Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    let mut total = 0u64;
    loop {
        let n = reader.read(&mut buf).map_err(|e| format!("download failed: {e}"))?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
        std::io::Write::write_all(&mut out, &buf[..n]).map_err(|e| e.to_string())?;
        total += n as u64;
    }
    drop(out);
    let got: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if total != size || got != sha {
        let _ = std::fs::remove_file(&part);
        return Err(CHECKSUM.into());
    }
    std::fs::rename(&part, dest).map_err(|e| e.to_string())
}

/// Which of the computer's own voices reads text here, if any.
pub fn system_voice(dir: &Path) -> Option<&'static str> {
    if cfg!(target_os = "macos") && found("say") {
        return Some("say");
    }
    if cfg!(windows) {
        return Some("windows");
    }
    // The voice `mosaik-mcp voice install` put in the data folder, then the computer's own.
    if crate::piper::ready(dir) {
        return Some("piper (mosaik-mcp voice install)");
    }
    ["piper", "espeak-ng", "espeak", "pico2wave"].into_iter().find(|c| found(c) && (*c != "piper" || std::env::var_os("PIPER_MODEL").is_some()))
}

/// Text read aloud by the computer's own voice, as 16 kHz mono.
pub fn system_speak(dir: &Path, words: &str, language: &str) -> Result<Vec<i16>, String> {
    use std::process::Command;
    let Some(v) = system_voice(dir) else {
        return Err("No voice on this computer to read text. The user can run `mosaik-mcp voice install` (a voice that runs on this computer, French and English, about 165 MB), or set a voice with the voice tool (ElevenLabs or an OpenAI-compatible API); or give an audio_path (a WAV).".into());
    };
    let out = crate::fsx::temp_file("say", "wav");
    let o = out.to_string_lossy().to_string();
    let lang = language.trim();
    let mut c = match v {
        "say" => {
            let mut c = Command::new("say");
            c.args(["--file-format=WAVE", "--data-format=LEI16@16000", "-o", &o, "--", words]);
            c
        }
        "windows" => {
            let mut c = Command::new("powershell");
            c.env("MOSAIK_SAY_TEXT", words).env("MOSAIK_SAY_OUT", &o).args([
                "-NoProfile",
                "-Command",
                "Add-Type -AssemblyName System.Speech; $s = New-Object System.Speech.Synthesis.SpeechSynthesizer; $s.SetOutputToWaveFile($env:MOSAIK_SAY_OUT); $s.Speak($env:MOSAIK_SAY_TEXT); $s.Dispose()",
            ]);
            c
        }
        "piper (mosaik-mcp voice install)" => {
            let (exe, model) = crate::piper::for_language(dir, lang).ok_or("The installed voice is incomplete: mosaik-mcp voice install again.")?;
            let mut c = Command::new(exe);
            c.arg("--model").arg(model).args(["--output_file", &o]);
            c
        }
        "piper" => {
            let model = std::env::var("PIPER_MODEL").map_err(|_| "piper needs PIPER_MODEL (the path of a voice .onnx).".to_string())?;
            let mut c = Command::new("piper");
            c.args(["--model", &model, "--output_file", &o]);
            c
        }
        "pico2wave" => {
            let l = match lang.get(..2).unwrap_or("en") {
                "fr" => "fr-FR",
                "de" => "de-DE",
                "es" => "es-ES",
                "it" => "it-IT",
                _ => "en-US",
            };
            let mut c = Command::new("pico2wave");
            c.args(["-l", l, "-w", &o, "--", words]);
            c
        }
        cmd => {
            let mut c = Command::new(cmd);
            if !lang.is_empty() {
                c.args(["-v", lang]);
            }
            c.args(["-w", &o, "--", words]);
            c
        }
    };
    let res = if v.starts_with("piper") {
        use std::io::Write;
        let mut child = c.stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::piped()).spawn().map_err(|e| e.to_string())?;
        child.stdin.take().map(|mut i| i.write_all(words.as_bytes()));
        child.wait_with_output().map_err(|e| e.to_string())?
    } else {
        c.output().map_err(|e| e.to_string())?
    };
    if !res.status.success() {
        let _ = std::fs::remove_file(&out);
        return Err(format!("{v} couldn't read the text: {}", String::from_utf8_lossy(&res.stderr).trim()));
    }
    let samples = read_wav(&out);
    let _ = std::fs::remove_file(&out);
    samples
}

/// The calls the engine knows, as an agent reads them.
pub fn describe(c: &Value, calls: &Calls) -> Value {
    let id = c["id"].as_str().unwrap_or_default();
    json!({
        "call_id": id, "network": c["network"], "who": c["name"], "state": c["state"],
        "direction": if c["outgoing"] == true { "outgoing" } else { "incoming" },
        "video": c["video"], "reason": c["reason"],
        "sound_here": calls.has_sound(id),
        "recording": calls.recording(id),
        "hung_up_because": calls.ended_why(id),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wav_round_trip_and_resample() {
        let dir = std::env::temp_dir().join(format!("mosaik-wav-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("a.wav");
        let tone: Vec<i16> = (0..1600).map(|i| ((i as f32 * 0.1).sin() * 10_000.0) as i16).collect();
        write_wav(&p, &tone).unwrap();
        assert_eq!(read_wav(&p).unwrap(), tone);
        // 48 kHz stereo 16-bit: a third of the samples, at 16 kHz mono.
        let mut b = std::fs::read(&p).unwrap();
        b[22] = 2;
        b[24..28].copy_from_slice(&48_000u32.to_le_bytes());
        b[32] = 4;
        std::fs::write(&p, &b).unwrap();
        assert_eq!(read_wav(&p).unwrap().len(), 1600 / 2 / 3);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn listen_only_hears_after_saying() {
        let calls = Calls::new(&std::env::temp_dir());
        let line = Arc::new(new_line());
        calls.lines.lock().unwrap().insert("c".into(), line.clone());
        // 1 s heard while saying (an echo of it), then 0.5 s of an answer, then silence.
        let loud: Vec<i16> = (0..RATE as usize * 3 / 2).map(|i| if i % 2 == 0 { 3000 } else { -3000 }).collect();
        line.heard.lock().unwrap().extend(&loud);
        line.heard.lock().unwrap().extend(std::iter::repeat_n(0i16, RATE as usize));
        line.heard_total.store(loud.len() as u64 + RATE as u64, Ordering::SeqCst);
        line.said_at.store(RATE as u64, Ordering::SeqCst);
        let (got, _) = calls.listen("c", Duration::from_millis(300), Duration::from_millis(200), false).unwrap();
        // The answer (0.5 s) and what followed, not the echo before it.
        assert!(got.len() <= RATE as usize * 3 / 2, "{} samples", got.len());
        assert!(got.len() >= RATE as usize / 2, "{} samples", got.len());
        // Something still being said: nothing heard counts yet.
        line.say.lock().unwrap().push(vec![1i16; 100]);
        line.heard.lock().unwrap().extend(&loud);
        let (got, _) = calls.listen("c", Duration::from_millis(200), Duration::from_millis(100), false).unwrap();
        assert!(got.is_empty());
    }

    #[test]
    fn trial_calls_end_at_90_seconds() {
        let t0 = Instant::now();
        // Limits of 5 minutes and no silence check: the trial's 90 s still end it.
        let mut w = Watch::new(5, 0).with_trial(Some(Duration::from_secs(90)));
        assert_eq!(w.tick(t0, true, true, false), None);
        assert_eq!(w.tick(t0 + Duration::from_secs(89), true, true, false), None);
        assert!(w.tick(t0 + Duration::from_secs(90), true, true, false).is_some_and(|why| why.contains("90 seconds")));
        // Ringing time doesn't count: from the moment it connects.
        let mut w = Watch::new(0, 0).with_trial(Some(Duration::from_secs(90)));
        assert_eq!(w.tick(t0, false, false, false), None);
        assert_eq!(w.tick(t0 + Duration::from_secs(60), true, false, false), None);
        assert_eq!(w.tick(t0 + Duration::from_secs(149), true, false, false), None);
        assert!(w.tick(t0 + Duration::from_secs(150), true, false, false).is_some());
    }

    #[test]
    fn watch_hangs_up() {
        use super::Watch;
        let t0 = Instant::now();
        let s = |x: u64| t0 + Duration::from_secs(x);
        // Too long: 5 minutes, someone speaking all along.
        let mut w = Watch::new(5, 20);
        assert!(w.tick(s(0), true, true, false).is_none());
        assert!(w.tick(s(299), true, true, false).is_none());
        assert!(w.tick(s(300), true, true, false).unwrap().contains("longest"));
        // Too quiet: 20 s with no voice.
        let mut w = Watch::new(5, 20);
        assert!(w.tick(s(0), true, true, false).is_none());
        assert!(w.tick(s(19), true, false, false).is_none());
        assert!(w.tick(s(20), true, false, false).unwrap().contains("spoke"));
        // Ringing doesn't count; the stop switch always ends it.
        let mut w = Watch::new(5, 20);
        assert!(w.tick(s(0), false, false, false).is_none());
        assert!(w.tick(s(100), false, false, false).is_none());
        assert!(w.tick(s(101), false, false, true).unwrap().contains("panic"));
        // 0: never.
        let mut w = Watch::new(0, 0);
        assert!(w.tick(s(0), true, false, false).is_none());
        assert!(w.tick(s(100_000), true, false, false).is_none());
    }

    fn new_line() -> Line {
        Line {
            name: String::new(),
            say: Mutex::default(),
            heard: Mutex::default(),
            heard_total: AtomicU64::new(0),
            said_at: AtomicU64::new(0),
            record: None,
            stop: AtomicBool::new(false),
            done: AtomicBool::new(false),
            saved: Mutex::default(),
            ended_why: Mutex::default(),
            up: AtomicBool::new(false),
        }
    }

    /// A made-up call: ringing/connecting until frame `up`, ended at frame `end`. What it gives
    /// back: an echo of what is said, and `answer` (frames from, to) of someone speaking.
    struct Fake {
        frame: std::cell::Cell<u32>,
        up: u32,
        end: u32,
        answer: (u32, u32),
        sent: std::cell::RefCell<Vec<i16>>,
        sent_before_up: std::cell::Cell<usize>,
        hung_up_at: std::cell::Cell<Option<u32>>,
    }

    impl Fake {
        fn new(up: u32, end: u32, answer: (u32, u32)) -> Fake {
            Fake { frame: 0.into(), up, end, answer, sent: Default::default(), sent_before_up: 0.into(), hung_up_at: None.into() }
        }
    }

    impl Media for Fake {
        fn state(&self) -> String {
            let f = self.frame.get();
            if self.hung_up_at.get().is_some() || f >= self.end { "ended" } else if f < self.up { "connecting" } else { "connected" }.into()
        }
        fn audio(&self, mic: Vec<u8>) -> Option<Vec<u8>> {
            if self.state() == "ended" {
                return None;
            }
            let f = self.frame.get();
            self.frame.set(f + 1);
            let mic: Vec<i16> = mic.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
            let talking = mic.iter().any(|x| *x != 0);
            if f < self.up && talking {
                self.sent_before_up.set(self.sent_before_up.get() + 1);
            }
            self.sent.borrow_mut().extend(mic.iter().filter(|x| **x != 0));
            let out: Vec<i16> = if (self.answer.0..self.answer.1).contains(&f) {
                (0..FRAME).map(|i| if i % 2 == 0 { 6000 } else { -6000 }).collect()
            } else if talking {
                mic.iter().map(|x| x / 2).collect()
            } else {
                vec![0; FRAME]
            };
            Some(out.iter().flat_map(|x| x.to_le_bytes()).collect())
        }
        fn hang_up(&self) {
            self.hung_up_at.set(Some(self.frame.get()));
        }
        fn paused(&self) -> bool {
            false
        }
    }

    /// A made-up call, picked up and silent, for the call agent's tests: what is said on it goes
    /// nowhere, twenty times faster than on a real one.
    impl Calls {
        pub(crate) fn attach_made_up(self: &Arc<Self>, id: &str) {
            struct Quiet;
            impl Media for Quiet {
                fn state(&self) -> String {
                    "connected".into()
                }
                fn audio(&self, _mic: Vec<u8>) -> Option<Vec<u8>> {
                    Some(vec![0; FRAME * 2])
                }
                fn hang_up(&self) {}
                fn paused(&self) -> bool {
                    false
                }
            }
            let line = Arc::new(new_line());
            self.lines.lock().unwrap().insert(id.into(), line.clone());
            std::thread::spawn(move || run_line(&Quiet, &line, Watch::new(0, 0), Duration::from_millis(1)));
        }
    }

    fn melody(secs: f64) -> Vec<i16> {
        (0..(RATE as f64 * secs) as usize).map(|i| 1000 + (i % 5000) as i16).collect()
    }

    #[test]
    fn nothing_said_before_the_media_is_up() {
        // 3 s of connecting (the ~10 s of the real call, shorter), then the media is up.
        let line = new_line();
        let m = melody(1.0);
        line.say.lock().unwrap().push(m.clone());
        let fake = Fake::new(150, 300, (0, 0));
        run_line(&fake, &line, Watch::new(0, 0), Duration::ZERO);
        assert_eq!(fake.sent_before_up.get(), 0, "sound sent before the media was up");
        // All of it, from its very first sample, in order.
        assert_eq!(*fake.sent.borrow(), m);
        assert!(line.say.lock().unwrap().is_empty());
    }

    #[test]
    fn the_echo_of_what_was_said_is_dropped_when_it_ends() {
        let line = new_line();
        line.say.lock().unwrap().push(melody(0.5)); // 25 frames, echoed back
        // Up at frame 10; said from 10 to 35; someone answers from frame 60 to 85.
        let fake = Fake::new(10, 120, (60, 85));
        run_line(&fake, &line, Watch::new(0, 0), Duration::ZERO);
        let heard = line.heard.lock().unwrap();
        assert!(heard.iter().all(|x| x.abs() == 6000 || *x == 0), "an echo of what was said is still there");
        assert_eq!(heard.iter().filter(|x| x.abs() == 6000).count(), 25 * FRAME);
    }

    #[test]
    fn no_hang_up_while_saying_then_after_the_silence() {
        // Silence limit 1 s; 2 s said once the media is up: not hung up while saying, hung up
        // about 1 s (50 frames) after the end, checked every 5 frames (real time here).
        let line = new_line();
        line.say.lock().unwrap().push(melody(2.0));
        let fake = Fake::new(5, 10_000, (0, 0));
        run_line(&fake, &line, Watch::new(0, 1), Duration::from_millis(20));
        let at = fake.hung_up_at.get().expect("hung up");
        let said_until = 5 + 100;
        assert!(at >= said_until + 40, "hung up at frame {at}, while or right after saying (until {said_until})");
        assert!(at <= said_until + 70, "hung up at frame {at}: the silence wasn't counted again");
        assert!(line.ended_why.lock().unwrap().as_deref().unwrap_or("").contains("spoke"));
    }

    #[test]
    fn giving_up_takes_back_its_own_words_only() {
        let mut q = SayQueue::default();
        let (a, b) = (q.push(vec![1; 10]), q.push(vec![2; 10]));
        let got = q.pop(4);
        assert_eq!((q.left(a), q.left(b)), (6, 10));
        q.put_back(&got);
        assert_eq!((q.left(a), q.len()), (10, 20));
        q.pop(4);
        assert_eq!(q.take_back(a), 6);
        assert_eq!(q.pop(100), vec![(b, 2); 10], "the other request's words stay whole");
        assert!(q.is_empty());
        // Across two blocks, given back in order.
        q.push(vec![1; 3]);
        q.push(vec![2; 3]);
        let got = q.pop(5);
        q.put_back(&got);
        assert_eq!(q.pop(9).iter().map(|(_, s)| *s).collect::<Vec<_>>(), vec![1, 1, 1, 2, 2, 2]);
    }

    #[test]
    fn nothing_claimed_said_on_a_call_nobody_took() {
        // Never picked up: an error after the wait, and nothing left to play later.
        let line = new_line();
        let e = say_on(&line, melody(0.5), true, Duration::from_millis(150)).unwrap_err();
        assert!(e.contains("Nobody picked up") && e.contains("nothing was said"), "{e}");
        assert!(line.say.lock().unwrap().is_empty());
        // Ended while ringing: said so.
        let line = new_line();
        let l2 = std::sync::Arc::new(line);
        let l3 = l2.clone();
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            l3.done.store(true, Ordering::SeqCst);
        });
        let e = say_on(&l2, melody(0.5), true, Duration::from_secs(5)).unwrap_err();
        t.join().unwrap();
        assert!(e.contains("without being picked up") && e.contains("nothing was said"), "{e}");
        let line = new_line();
        // Ended: refused at once.
        line.done.store(true, Ordering::SeqCst);
        assert!(say_on(&line, melody(0.1), true, Duration::from_secs(5)).unwrap_err().contains("ended"));
        // Not waiting: queued, and said so.
        let line = new_line();
        assert_eq!(say_on(&line, melody(1.0), false, Duration::from_secs(5)).unwrap(), Said::Queued(1.0));
    }

    #[test]
    fn a_click_is_no_speech() {
        let mut s = Steady::default();
        // A click (40 ms), then silence: never speech.
        assert!([true, true, false, false, false, false].iter().all(|v| !s.speech(*v)));
        // A short word: speech from its third frame, held over a gap between two sounds.
        assert_eq!([true, true, true, false, true, false, false, false].map(|v| s.speech(v)), [false, false, true, true, true, true, false, false]);
    }

    #[test]
    fn levels() {
        assert_eq!(rms(&[]), 0.0);
        assert!(rms(&[1000, -1000]) > 999.0);
    }
}
