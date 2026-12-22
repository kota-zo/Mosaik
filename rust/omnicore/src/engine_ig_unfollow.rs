// Unfollowing a list of people on Instagram (those who don't follow back), the way a person
// would: one at a time with a pause of 20 to 40 s between them, at most HOUR_CAP an hour and
// DAY_CAP a day (unfollows counted per account across restarts), and stopped at the first
// refusal of any kind: a rate limit ("Please wait a few minutes"), an action block
// (feedback_required), a check of the account (challenge), or anything else. Instagram counts
// unfollows in bursts against the account; nothing here retries a refusal.
//
// It runs in the engine, so it goes on whatever screen the app shows, and can be paused,
// resumed or cancelled. Each step is told to the app as an "ig_unfollow" change (its status);
// `instagram_unfollow_status` gives it on demand. A Premium feature, as the audience is.

use std::collections::{HashMap, VecDeque};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use serde_json::{Value, json};

use crate::engine::{Engine, EngineError};
use crate::inbox::now_ms;

type R<T> = Result<T, EngineError>;

pub const HOUR_CAP: usize = 30;
pub const DAY_CAP: usize = 150;
/// The pause between two unfollows (ms), drawn each time.
const PACE_MS: (u64, u64) = (20_000, 40_000);
/// After a refusal, no new batch for this long.
const COOL_DOWN_MS: i64 = 6 * 3_600_000;
const HOUR_MS: i64 = 3_600_000;
const DAY_MS: i64 = 24 * HOUR_MS;

#[derive(Clone, Copy, PartialEq, Debug)]
enum State {
    Running,
    /// Waiting for the hour's or the day's cap to free a place.
    Waiting,
    Paused,
    Done,
    Cancelled,
    /// Stopped at a refusal (see `stop`).
    Stopped,
}

impl State {
    fn name(self) -> &'static str {
        match self {
            State::Running => "running",
            State::Waiting => "waiting",
            State::Paused => "paused",
            State::Done => "done",
            State::Cancelled => "cancelled",
            State::Stopped => "stopped",
        }
    }

    fn ended(self) -> bool {
        matches!(self, State::Done | State::Cancelled | State::Stopped)
    }
}

struct Job {
    state: State,
    left: VecDeque<String>,
    done: Vec<String>,
    total: usize,
    /// When the next unfollow is due (ms).
    next_at: i64,
    /// Why it stopped: "limited" (Instagram limits the account), "check" (it wants the account
    /// checked), "failed" (anything else); and Instagram's words.
    stop: &'static str,
    error: String,
    /// The task that runs it is alive.
    running: bool,
    /// The account's Instagram ID (the app tells its accounts' changes apart by it).
    login: String,
    /// Which batch of the account this is: a batch started again after one ended is a new
    /// one, which the task of the old one (still finishing an unfollow or a pause) leaves be.
    generation: u64,
}

impl Job {
    fn status(&self, log: &[i64], now: i64) -> Value {
        json!({
            "login": self.login, "state": self.state.name(), "total": self.total, "done": self.done, "left": self.left.len(),
            "next_at": if self.state.ended() || self.state == State::Paused { 0 } else { self.next_at },
            "stop": self.stop, "error": self.error,
            "hour": in_window(log, now, HOUR_MS), "day": in_window(log, now, DAY_MS), "hour_cap": HOUR_CAP, "day_cap": DAY_CAP,
        })
    }
}

/// The batches, by account (its setting key).
fn jobs() -> std::sync::MutexGuard<'static, HashMap<String, Job>> {
    static JOBS: OnceLock<Mutex<HashMap<String, Job>>> = OnceLock::new();
    JOBS.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}

/// A new batch's generation, never used before in this process.
fn next_generation() -> u64 {
    static GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    GEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// The batch of [key] if it is still generation [generation] (the one a task runs).
fn job_of<'a>(all: &'a mut HashMap<String, Job>, key: &str, generation: u64) -> Option<&'a mut Job> {
    all.get_mut(key).filter(|j| j.generation == generation)
}

/// Writes the outcome of one unfollow to the batch that asked for it; false when that batch is
/// gone or was replaced by a newer one (the outcome is then not put in the newer one).
fn settle(all: &mut HashMap<String, Job>, key: &str, generation: u64, id: &str, r: &Result<(), String>, now: i64) -> bool {
    let Some(j) = job_of(all, key, generation) else { return false };
    match r {
        Ok(()) => {
            j.left.retain(|x| x != id);
            j.done.push(id.to_string());
            j.next_at = now + pace();
        }
        Err(e) => {
            j.state = State::Stopped;
            j.stop = refusal(e);
            j.error = e.clone();
        }
    }
    true
}

fn in_window(log: &[i64], now: i64, window: i64) -> usize {
    log.iter().filter(|t| now - **t < window).count()
}

/// How long to wait before the next unfollow so neither cap is passed (0: now).
pub(crate) fn cap_wait(log: &[i64], now: i64) -> i64 {
    let mut wait = 0;
    for (window, cap) in [(HOUR_MS, HOUR_CAP), (DAY_MS, DAY_CAP)] {
        let mut recent: Vec<i64> = log.iter().copied().filter(|t| now - t < window).collect();
        if recent.len() >= cap {
            recent.sort_unstable();
            // The one that has to leave the window for a place to free up.
            let oldest = recent[recent.len() - cap];
            wait = wait.max(oldest + window - now + 1_000);
        }
    }
    wait
}

/// Why Instagram refused, from its answer: "limited", "check" or "failed".
pub(crate) fn refusal(e: &str) -> &'static str {
    let e = e.to_lowercase();
    if ["check the account", "challenge", "checkpoint", "log in again", "login_required"].iter().any(|k| e.contains(k)) {
        "check"
    } else if ["429", "wait a few minutes", "please wait", "try again later", "feedback_required", "spam", "action blocked", "rate limit", "too many"].iter().any(|k| e.contains(k)) {
        "limited"
    } else {
        "failed"
    }
}

fn pace() -> i64 {
    crate::client_id::jitter(Duration::from_millis((PACE_MS.0 + PACE_MS.1) / 2), (PACE_MS.1 - PACE_MS.0) as f64 / (PACE_MS.0 + PACE_MS.1) as f64)
        .as_millis()
        .clamp(PACE_MS.0 as u128, PACE_MS.1 as u128) as i64
}

fn parse_log(s: Option<String>, now: i64) -> Vec<i64> {
    s.unwrap_or_default().split(',').filter_map(|t| t.parse().ok()).filter(|t| now - t < DAY_MS).collect()
}

/// The batches' side of the engine: its database and the app's changes.
struct Side(std::sync::Arc<crate::inbox::Inbox>);

impl Side {
    fn unfollow_log(&self, key: &str) -> Vec<i64> {
        parse_log(self.0.setting(&format!("{key}_log")), now_ms())
    }

    fn unfollow_emit(&self, key: &str, login: &str) {
        let status = self.unfollow_status_of(key, login);
        self.0.emit("ig_unfollow", "", "", "instagram", Some(status));
    }

    fn unfollow_status_of(&self, key: &str, login: &str) -> Value {
        let log = self.unfollow_log(key);
        let now = now_ms();
        let mut v = jobs().get(key).map(|j| j.status(&log, now)).unwrap_or_else(|| {
            json!({ "login": login, "state": "idle", "total": 0, "done": [], "left": 0, "next_at": 0, "stop": "", "error": "",
                    "hour": in_window(&log, now, HOUR_MS), "day": in_window(&log, now, DAY_MS), "hour_cap": HOUR_CAP, "day_cap": DAY_CAP })
        });
        let cool = self.0.setting(&format!("{key}_cool")).and_then(|t| t.parse::<i64>().ok()).unwrap_or(0);
        v["cool_until"] = json!(if cool > now { cool } else { 0 });
        v
    }

    /// Runs the batch of [key] until it ends; one task per account.
    async fn unfollow_run(&self, ig: crate::ig::Ig, key: String, generation: u64) {
        let login = ig.me().unwrap_or_default();
        loop {
            // What to do now: wait (paused, or a cap), stop, or unfollow the next one.
            let now = now_ms();
            let log = self.unfollow_log(&key);
            let next = {
                let mut all = jobs();
                let Some(j) = job_of(&mut all, &key, generation) else { return };
                if j.state.ended() {
                    j.running = false;
                    None
                } else if j.state == State::Paused || now < j.next_at {
                    Some(None)
                } else if j.left.is_empty() {
                    j.state = State::Done;
                    j.running = false;
                    None
                } else {
                    let wait = cap_wait(&log, now);
                    if wait > 0 {
                        let changed = j.state != State::Waiting;
                        j.state = State::Waiting;
                        j.next_at = now + wait;
                        Some(Some((String::new(), changed)))
                    } else {
                        j.state = State::Running;
                        Some(Some((j.left.front().cloned().unwrap_or_default(), false)))
                    }
                }
            };
            match next {
                None => {
                    self.unfollow_emit(&key, &login);
                    return;
                }
                // Checked again every second: a pause, a cancel or the time come.
                Some(None) => tokio::time::sleep(Duration::from_secs(1)).await,
                Some(Some((id, changed))) if id.is_empty() => {
                    if changed {
                        self.unfollow_emit(&key, &login);
                    }
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
                Some(Some((id, _))) => {
                    let r = crate::engine_ig_follow::set_follow(&ig, &id, false).await.map(|_| ()).map_err(|e| e.to_string());
                    let now = now_ms();
                    let ours = settle(&mut jobs(), &key, generation, &id, &r, now);
                    // What Instagram did is counted for the account all the same.
                    match r {
                        Ok(_) => {
                            let mut log = self.unfollow_log(&key);
                            log.push(now);
                            self.0.set_setting(&format!("{key}_log"), &log.iter().map(i64::to_string).collect::<Vec<_>>().join(","));
                        }
                        Err(e) => {
                            log::warn!("instagram unfollow batch: stopped: {e}");
                            if refusal(&e) != "failed" {
                                self.0.set_setting(&format!("{key}_cool"), &(now + COOL_DOWN_MS).to_string());
                            }
                        }
                    }
                    self.unfollow_emit(&key, &login);
                    if !ours {
                        return;
                    }
                }
            }
        }
    }
}

#[uniffi::export]
impl Engine {
    /// Unfollows these people (a JSON list of Instagram IDs) one after the other, paced (see
    /// above); people added while a batch runs join it. Returns the status, as
    /// `instagram_unfollow_status`.
    pub fn instagram_unfollow_many(&self, login_id: String, ids_json: String) -> R<String> {
        self.paid_allowed("audience")?;
        let ids: Vec<String> = serde_json::from_str::<Vec<String>>(&ids_json).map_err(|_| EngineError::msg("bad list of people"))?;
        let ids: Vec<String> = ids.into_iter().filter(|i| !i.is_empty() && i.chars().all(|c| c.is_ascii_digit())).collect();
        let ig = self.ig.of(&login_id);
        let key = ig.skey("unfollow");
        let login = ig.me().unwrap_or_default();
        let cool = self.inbox.setting(&format!("{key}_cool")).and_then(|t| t.parse::<i64>().ok()).unwrap_or(0);
        if cool > now_ms() {
            return Err(EngineError::msg("Instagram is limiting this account. Try again later."));
        }
        let start = {
            let mut all = jobs();
            let fresh = || Job {
                state: State::Running, left: VecDeque::new(), done: vec![], total: 0, next_at: 0, stop: "", error: String::new(), running: false, login: login.clone(),
                generation: next_generation(),
            };
            let j = all.entry(key.clone()).or_insert_with(fresh);
            if j.state.ended() {
                *j = fresh();
            }
            for id in ids {
                if !j.left.contains(&id) && !j.done.contains(&id) {
                    j.left.push_back(id);
                    j.total += 1;
                }
            }
            let start = !j.running && !j.left.is_empty();
            if start {
                j.running = true;
            }
            start.then_some(j.generation)
        };
        let side = Side(self.inbox.clone());
        let status = side.unfollow_status_of(&key, &login).to_string();
        if let Some(generation) = start {
            let k = key.clone();
            self.rt.spawn(async move { side.unfollow_run(ig, k, generation).await });
        }
        Ok(status)
    }

    /// Pauses the account's batch, or resumes it.
    pub fn instagram_unfollow_pause(&self, login_id: String, pause: bool) -> String {
        let ig = self.ig.of(&login_id);
        let (key, login) = (ig.skey("unfollow"), ig.me().unwrap_or_default());
        if let Some(j) = jobs().get_mut(&key).filter(|j| !j.state.ended()) {
            j.state = if pause { State::Paused } else { State::Running };
            if !pause {
                // Resumed: the pause between two still holds, counted from now.
                j.next_at = j.next_at.max(now_ms() + 3_000);
            }
        }
        let side = Side(self.inbox.clone());
        side.unfollow_emit(&key, &login);
        side.unfollow_status_of(&key, &login).to_string()
    }

    /// Cancels the account's batch (those already unfollowed stay so).
    pub fn instagram_unfollow_cancel(&self, login_id: String) -> String {
        let ig = self.ig.of(&login_id);
        let (key, login) = (ig.skey("unfollow"), ig.me().unwrap_or_default());
        if let Some(j) = jobs().get_mut(&key).filter(|j| !j.state.ended()) {
            j.state = State::Cancelled;
            j.left.clear();
        }
        let side = Side(self.inbox.clone());
        side.unfollow_emit(&key, &login);
        side.unfollow_status_of(&key, &login).to_string()
    }

    /// The account's batch: `{state, total, done: [ids], left, next_at, stop, error, hour,
    /// day, hour_cap, day_cap, cool_until}`. state: idle, running, waiting (a cap), paused,
    /// done, cancelled or stopped (stop: limited, check or failed; error: Instagram's words).
    pub fn instagram_unfollow_status(&self, login_id: String) -> String {
        let ig = self.ig.of(&login_id);
        Side(self.inbox.clone()).unfollow_status_of(&ig.skey("unfollow"), &ig.me().unwrap_or_default()).to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caps_hold_an_hour_and_a_day() {
        let now = 10 * DAY_MS;
        assert_eq!(cap_wait(&[], now), 0);
        // 29 in the last hour: one more may go now; 30: wait for the oldest to leave the hour.
        let hour: Vec<i64> = (0..29).map(|i| now - 60_000 * (i + 1)).collect();
        assert_eq!(cap_wait(&hour, now), 0);
        let mut full = hour.clone();
        full.push(now - 59 * 60_000);
        let w = cap_wait(&full, now);
        assert!(w > 0 && w <= 60_000 + 1_000, "{w}");
        // 150 today, spread over the day: wait until the oldest is a day old.
        let day: Vec<i64> = (0..150).map(|i| now - DAY_MS + 3_600_000 + i * 60_000).collect();
        assert!(cap_wait(&day, now) >= 3_600_000);
        // Older entries are dropped as the log is read.
        let log = parse_log(Some(format!("{},{},x", now - DAY_MS - 1, now - 5)), now);
        assert_eq!(log, vec![now - 5]);
    }

    #[test]
    fn refusals_are_told_apart() {
        assert_eq!(refusal("Instagram (usePolarisUnfollowMutation): Please wait a few minutes before you try again."), "limited");
        assert_eq!(refusal("usePolarisUnfollowMutation: HTTP 429 Too Many Requests, not JSON"), "limited");
        assert_eq!(refusal("Instagram (x): feedback_required"), "limited");
        assert_eq!(refusal("Instagram wants to check the account: open Instagram, then log in again"), "check");
        assert_eq!(refusal("Instagram did not unfollow this account"), "failed");
        for _ in 0..50 {
            let p = pace();
            assert!((PACE_MS.0 as i64..=PACE_MS.1 as i64).contains(&p), "{p}");
        }
    }

    #[test]
    fn a_status_says_where_it_is() {
        let j = Job {
            state: State::Paused, left: VecDeque::from(vec!["2".to_string()]), done: vec!["1".into()], total: 2, next_at: 99, stop: "", error: String::new(), running: true, login: "7".into(), generation: 1,
        };
        let s = j.status(&[1_000], 2_000);
        assert_eq!(s["state"], "paused");
        assert_eq!(s["left"], 1);
        assert_eq!(s["done"], json!(["1"]));
        assert_eq!(s["next_at"], 0);
        assert_eq!(s["hour"], 1);
    }

    /// A batch cancelled then started again is a new one: the old task's unfollow, finishing
    /// late, is not written into it (nor its refusal), and the old task stops.
    #[test]
    fn an_old_task_leaves_a_batch_started_again_be() {
        let mut all = HashMap::new();
        let job = |generation| Job {
            state: State::Running, left: VecDeque::from(vec!["5".to_string()]), done: vec![], total: 1, next_at: 0, stop: "", error: String::new(), running: false, login: "7".into(), generation,
        };
        all.insert("k".to_string(), job(2));
        assert!(!settle(&mut all, "k", 1, "5", &Ok(()), 10));
        assert!(!settle(&mut all, "k", 1, "5", &Err("Please wait a few minutes".into()), 10));
        let j = &all["k"];
        assert_eq!((j.left.len(), j.done.len(), j.state, j.stop), (1, 0, State::Running, ""));
        assert!(settle(&mut all, "k", 2, "5", &Ok(()), 10));
        assert_eq!((all["k"].left.len(), all["k"].done.clone()), (0, vec!["5".to_string()]));
        assert!(job_of(&mut all, "k", 1).is_none() && next_generation() != next_generation());
    }
}
