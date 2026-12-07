//! The engine, opened once for the app: its changes go to the UI as "engine-change" events, and
//! the UI calls its methods by name (engine_api.rs, generated).

use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex};

use omnicore::{ChangeListener, Engine};
use serde_json::Value;
use tauri::{AppHandle, Emitter, Manager};

/// The UI's event with each change, as the engine's JSON text.
pub const CHANGE_EVENT: &str = "engine-change";

/// Opened in the background at start: calls wait for it.
#[derive(Default)]
pub struct EngineSlot {
    state: Mutex<Option<Result<Arc<Engine>, String>>>,
    ready: Condvar,
}

impl EngineSlot {
    pub fn set(&self, r: Result<Arc<Engine>, String>) {
        *self.state.lock().unwrap() = Some(r);
        self.ready.notify_all();
    }

    /// The engine once open (blocks until then).
    pub fn wait(&self) -> Result<Arc<Engine>, String> {
        let mut s = self.state.lock().unwrap();
        while s.is_none() {
            s = self.ready.wait(s).unwrap();
        }
        s.as_ref().unwrap().clone()
    }

    /// The engine, if it is open already.
    pub fn get(&self) -> Option<Arc<Engine>> {
        self.state.lock().unwrap().as_ref().and_then(|r| r.as_ref().ok().cloned())
    }
}

struct Listener {
    app: AppHandle,
}

impl ChangeListener for Listener {
    fn on_change(&self, change_json: String) {
        crate::calls::on_change(&self.app, &change_json);
        let _ = self.app.emit(CHANGE_EVENT, change_json);
    }
}

pub fn data_dir<R: tauri::Runtime>(app: &AppHandle<R>) -> PathBuf {
    // MOSAIK_DATA overrides (tests, a second profile).
    if let Some(d) = std::env::var_os("MOSAIK_DATA") {
        return PathBuf::from(d);
    }
    app.path().app_data_dir().unwrap_or_else(|_| PathBuf::from(".mosaik")).join("core-rs")
}

/// The system's language as a BCP 47 tag ("fr-FR"), for the names networks write.
pub fn locale() -> String {
    for k in ["LC_ALL", "LC_MESSAGES", "LANG"] {
        if let Ok(v) = std::env::var(k) {
            let tag = v.split(['.', '@']).next().unwrap_or("").replace('_', "-");
            if !tag.is_empty() && tag != "C" && tag != "POSIX" {
                return tag;
            }
        }
    }
    "en-US".into()
}

/// Opens the engine on its own thread, then connects every account.
pub fn open(app: AppHandle) {
    std::thread::Builder::new()
        .name("engine-open".into())
        .spawn(move || {
            let dir = data_dir(&app);
            log::info!("opening the engine in {}", dir.display());
            // A panic while opening still answers the calls waiting for the engine (they would
            // wait forever, and the window with them).
            let opened = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| open_engine(&app, &dir)));
            let r = opened.unwrap_or_else(|_| Err("The engine stopped while opening. Restart Mosaik; if it happens again, send a report.".to_string()));
            let slot = app.state::<EngineSlot>();
            slot.set(r.clone());
            let _ = app.emit("engine-ready", r.as_ref().err().cloned());
            match r {
                Ok(engine) => {
                    if let Err(e) = engine.start() {
                        log::warn!("some networks failed to start: {e}");
                    }
                    crate::netwatch::run(engine.clone());
                    crate::scheduler::run(app.clone(), engine);
                }
                Err(e) => log::error!("the engine failed to open: {e}"),
            }
        })
        .expect("engine thread");
}

/// Opens the engine and gives it the vault key (engine-open thread).
fn open_engine(app: &AppHandle, dir: &std::path::Path) -> Result<Arc<Engine>, String> {
    let key = crate::vault::key();
    // Before it opens: the engine's databases and session files are encrypted with the
    // keyring's key (those of older versions converted at this open).
    if let Some(bytes) = key.as_deref().and_then(crate::vault::key_bytes)
        && let Err(e) = omnicore::set_storage_key(bytes.to_vec())
    {
        log::warn!("data key refused: {e}");
    }
    let engine = Engine::open(dir.to_string_lossy().to_string(), Arc::new(Listener { app: app.clone() })).map_err(|e| {
        let e = e.to_string();
        // Encrypted before, and the keyring can't give the key now: nothing opened or changed.
        if key.is_none() && e.contains(omnicore::at_rest::LOCKED) { crate::vault::KEYRING_NEEDED.to_string() } else { e }
    })?;
    engine.set_locale(locale());
    // Before start: the logins stored here are sealed with the keyring's key.
    match key {
        Some(k) => {
            if let Err(e) = engine.link_set_vault_key(k) {
                log::warn!("vault key refused: {e}");
            }
        }
        // Logins sealed before and no key to open them: every account would look
        // logged out and new logins would be kept in the clear. Not started.
        None if engine.has_sealed_logins() => {
            log::error!("system keyring unavailable and the stored logins are sealed with its key");
            return Err(crate::vault::KEYRING_NEEDED.to_string());
        }
        None => {}
    }
    engine.link_set_name(crate::vault::device_name());
    Ok(engine)
}

/// The UI's one way into the engine: a method by name, its arguments by name.
#[tauri::command]
pub async fn engine_call(app: AppHandle, method: String, args: Value) -> Result<Value, String> {
    // Engine methods block (they wait on the network): never on the UI's threads.
    tauri::async_runtime::spawn_blocking(move || {
        crate::media::check_engine_call(&app, &method, &args)?;
        let engine = app.state::<EngineSlot>().wait()?;
        crate::engine_api::dispatch(&engine, &method, &args)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Whether the engine opened ("" when it did, else why not); waits for it.
#[tauri::command]
pub async fn engine_status(app: AppHandle) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || Ok(app.state::<EngineSlot>().wait().err().unwrap_or_default()))
        .await
        .map_err(|e| e.to_string())?
}

/// The engine's methods the UI may call (to check api.gen.ts against the engine linked in).
#[tauri::command]
pub fn engine_methods() -> Vec<&'static str> {
    crate::engine_api::METHODS.to_vec()
}

/// A QR code as rows of dark/light modules, for the UI to draw.
#[tauri::command]
pub fn qr_matrix(data: String) -> Option<(u32, Vec<bool>)> {
    omnicore::qr_matrix(data).map(|q| (q.size, q.dark))
}

/// Where the engine keeps its data (Settings → Storage).
#[tauri::command]
pub fn engine_data_dir(app: AppHandle) -> String {
    data_dir(&app).to_string_lossy().to_string()
}
