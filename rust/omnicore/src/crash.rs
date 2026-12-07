// Engine panics written where the app keeps its crash reports, so the next start offers them
// as it does the app's own (Android: filesDir/core/logs/crash-<ms>.txt, read by Protect.kt's
// CrashReports; the engine's own folder is filesDir/core-rs). Nothing is sent anywhere.
//
// A panic usually unwinds (a call to the engine turns into an error, a background task ends)
// and the process goes on; only some abort it. The hook can't tell which, so it writes the
// report as a crash at once, and the engine, still running a few seconds later, files it
// among the reports already seen ("seen-crash-…", kept a week for a problem report): only a
// report whose process died stays to be offered at the next start.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, Once};
use std::time::{Duration, Instant};

/// Reports written in this run, filed as seen once the process outlived them.
static WRITTEN: Mutex<Vec<(PathBuf, Instant)>> = Mutex::new(Vec::new());
/// How long the process must go on after a panic for it not to count as a crash.
const SURVIVED: Duration = Duration::from_secs(5);
/// At most this many reports a run (a panic repeating in a loop).
const MAX_REPORTS: usize = 5;

/// Where the app looks for crash reports, for the engine in `engine_dir`.
pub(crate) fn logs_dir(engine_dir: &Path) -> PathBuf {
    if cfg!(target_os = "android") {
        engine_dir.parent().unwrap_or(engine_dir).join("core").join("logs")
    } else {
        engine_dir.join("logs")
    }
}

/// Installs the panic hook, once per process (the first engine opened names the folder).
pub(crate) fn install(engine_dir: &Path) {
    if cfg!(test) {
        return;
    }
    static ONCE: Once = Once::new();
    let dir = logs_dir(engine_dir);
    ONCE.call_once(move || {
        let previous = std::panic::take_hook();
        let hook_dir = dir.clone();
        std::panic::set_hook(Box::new(move |info| {
            write(&hook_dir, info);
            previous(info);
        }));
        let _ = std::thread::Builder::new().name("crash-reports".into()).spawn(|| {
            loop {
                std::thread::sleep(Duration::from_secs(2));
                file_survived(Instant::now());
            }
        });
    });
}

fn write(dir: &Path, info: &std::panic::PanicHookInfo<'_>) {
    let mut written = WRITTEN.lock().unwrap_or_else(|e| e.into_inner());
    if written.len() >= MAX_REPORTS {
        return;
    }
    let message = info
        .payload()
        .downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| info.payload().downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "(no message)".into());
    let message = scrub(&message);
    let at = info.location().map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column())).unwrap_or_default();
    let thread = std::thread::current().name().unwrap_or("unnamed").to_string();
    let text = report(&crate::client_id::app_version(), &thread, &message, &at, &std::backtrace::Backtrace::force_capture().to_string());
    let _ = std::fs::create_dir_all(dir);
    let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    let path = dir.join(format!("crash-{ms}.txt"));
    if std::fs::write(&path, text).is_ok() {
        written.push((path, Instant::now()));
    }
}

/// A panic's message as a report may carry it: the user may send reports, and a message can
/// hold what the engine was reading (a cut string's text, an error with an address, a token or
/// a phone number). Quoted text is dropped, long numbers and long tokens are masked, and the
/// whole is kept short.
pub(crate) fn scrub(message: &str) -> String {
    // "byte index 5 is not a char boundary; it is inside 'é' (bytes 4..6) of `<the text>`".
    let message = match message.find(" of `") {
        Some(at) if message.contains("char boundary") || message.contains("out of range for string") || message.contains("byte index") => &message[..at],
        _ => message,
    };
    // Words: kept unless they look like data (6 digits or more, or 20 characters or more).
    let word = |w: &str| if w.chars().filter(char::is_ascii_digit).count() >= 6 || w.chars().count() >= 20 { "…".to_string() } else { w.to_string() };
    let mut out = String::new();
    let mut run = String::new();
    let mut quote: Option<(char, String)> = None;
    for c in message.chars() {
        if let Some((q, inner)) = quote.as_mut() {
            if c == *q {
                // Quoted text is what the code was reading: only short, plain words stay.
                let keep = inner.chars().count() <= 24 && inner.split_whitespace().all(|w| word(w) == w);
                out.push(c);
                out.push_str(if keep { inner } else { "…" });
                out.push(c);
                quote = None;
            } else {
                inner.push(c);
            }
            continue;
        }
        if c.is_ascii_alphanumeric() || "_-+/=.%@:".contains(c) {
            run.push(c);
            continue;
        }
        out.push_str(&word(&run));
        run.clear();
        if c == '`' || c == '"' {
            quote = Some((c, String::new()));
        } else {
            out.push(c);
        }
    }
    out.push_str(&word(&run));
    if quote.is_some() {
        out.push_str(" …");
    }
    out.chars().take(300).collect()
}

/// The report's text, like the app's own reports.
pub(crate) fn report(version: &str, thread: &str, message: &str, at: &str, backtrace: &str) -> String {
    format!("Mosaik {version} (engine)\nThread: {thread}\n\nPanic: {message}\nAt: {at}\n\nBacktrace:\n{backtrace}\n")
}

/// The reports of panics the process outlived, filed among those already seen.
fn file_survived(now: Instant) {
    let mut written = WRITTEN.lock().unwrap_or_else(|e| e.into_inner());
    for (path, at) in written.iter_mut() {
        if now.duration_since(*at) < SURVIVED || path.as_os_str().is_empty() {
            continue;
        }
        if let (Some(dir), Some(name)) = (path.parent(), path.file_name().and_then(|n| n.to_str())) {
            let _ = std::fs::rename(&*path, dir.join(format!("seen-{name}")));
        }
        // Kept in the list (emptied), so the cap still counts it.
        *path = PathBuf::new();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_go_where_the_app_reads_them() {
        let here = logs_dir(Path::new("/data/user/0/chat.mosaik/files/core-rs"));
        if cfg!(target_os = "android") {
            assert_eq!(here, Path::new("/data/user/0/chat.mosaik/files/core/logs"));
        } else {
            assert_eq!(here, Path::new("/data/user/0/chat.mosaik/files/core-rs/logs"));
        }
        let r = report("1.0.0-beta.4", "chat-keeper", "index out of bounds", "src/engine_chat.rs:10:5", "0: main");
        assert!(r.starts_with("Mosaik 1.0.0-beta.4 (engine)\nThread: chat-keeper\n"));
        assert!(r.contains("Panic: index out of bounds\nAt: src/engine_chat.rs:10:5"));
    }

    #[test]
    fn panic_messages_keep_no_data() {
        let cut = scrub("byte index 5 is not a char boundary; it is inside 'é' (bytes 4..6) of `secret message text`");
        assert!(!cut.contains("secret"), "{cut}");
        assert!(cut.starts_with("byte index 5 is not a char boundary"), "{cut}");
        let unwrap = scrub("called `Result::unwrap()` on an `Err` value: Http(\"https://x.y/a?token=abcdefghijklmnopqrstuvwxyz\") for +33612345678");
        assert!(unwrap.contains("`Result::unwrap()`"), "{unwrap}");
        assert!(!unwrap.contains("token") && !unwrap.contains("612345678"), "{unwrap}");
        assert_eq!(scrub("index out of bounds: the len is 3 but the index is 7"), "index out of bounds: the len is 3 but the index is 7");
        assert!(scrub(&"x ".repeat(400)).chars().count() <= 300);
    }

    /// A report whose process went on is filed as seen; a fresh one stays offered.
    #[test]
    fn a_panic_the_process_outlived_is_not_offered_as_a_crash() {
        let dir = std::env::temp_dir().join(format!("omni-crash-{}-{}", std::process::id(), crate::inbox::now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        let (old, new) = (dir.join("crash-1.txt"), dir.join("crash-2.txt"));
        std::fs::write(&old, "a").unwrap();
        std::fs::write(&new, "b").unwrap();
        let now = Instant::now();
        WRITTEN.lock().unwrap().extend([(old.clone(), now - SURVIVED), (new.clone(), now)]);
        file_survived(now);
        assert!(!old.exists() && dir.join("seen-crash-1.txt").exists());
        assert!(new.exists());
        WRITTEN.lock().unwrap().clear();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
