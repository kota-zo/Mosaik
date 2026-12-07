//! Scheduled messages: what Android's alarm does, a thread that wakes when the next one is due.

use std::sync::Arc;
use std::time::Duration;

use omnicore::Engine;
use tauri::AppHandle;

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

pub fn run(_app: AppHandle, engine: Arc<Engine>) {
    std::thread::Builder::new()
        .name("scheduled".into())
        .spawn(move || {
            loop {
                let next = engine.next_scheduled();
                let now = now_ms();
                if next > 0 && next <= now {
                    engine.send_due_now();
                    // Never a busy loop if a due message can't be taken (its database busy).
                    std::thread::sleep(Duration::from_millis(500));
                    continue;
                }
                // At most 20 s: a message scheduled meanwhile is picked up soon enough.
                let wait = if next > 0 { (next - now).clamp(200, 20_000) } else { 20_000 };
                std::thread::sleep(Duration::from_millis(wait as u64));
            }
        })
        .expect("scheduler thread");
}
