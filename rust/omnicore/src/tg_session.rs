//! Telegram's session (data centres, known peers, update state) kept in a JSON file.
//!
//! grammers' own SQLite storage brings a second SQLite library, so the session is held in
//! memory, as grammers' MemorySession does (whose logic this follows; grammers is MIT or
//! Apache-2.0), and written to disk when it changes.

use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use grammers_session::types::{ChannelState, DcOption, PeerId, PeerInfo, UpdateState, UpdatesState};
use grammers_session::{BoxFuture, Session, SessionData};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
struct Saved {
    home_dc: i32,
    dc_options: Vec<DcOption>,
    peers: Vec<PeerInfo>,
    updates: UpdatesState,
}

pub struct FileSession {
    data: Mutex<SessionData>,
    path: PathBuf,
    dirty: AtomicBool,
    /// Set by clear() (logged out), or when the file couldn't be read: nothing is written
    /// any more (a late save would bring a key back, or write over the one on disk).
    closed: AtomicBool,
}

/// One session file written at a time (the saving loop, a data centre's new key and a
/// reconnection may all save at once).
static WRITING: Mutex<()> = Mutex::new(());

#[derive(Debug)]
pub struct SessionError(String);

impl std::fmt::Display for SessionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for SessionError {}

impl FileSession {
    pub fn open(path: PathBuf) -> Self {
        let mut data = SessionData::default();
        let mut closed = false;
        match crate::at_rest::read_file(&path) {
            Ok(b) => match serde_json::from_slice::<Saved>(&b) {
                Ok(saved) => {
                    data.home_dc = saved.home_dc;
                    for o in saved.dc_options {
                        data.dc_options.insert(o.id, o);
                    }
                    for p in saved.peers {
                        data.peer_infos.insert(p.id(), p);
                    }
                    data.updates_state = saved.updates;
                }
                Err(e) => {
                    // Kept aside (its login key may still be good), then a new session starts.
                    let aside = path.with_extension(format!("corrupt-{}", crate::inbox::now_ms()));
                    let moved = std::fs::rename(&path, &aside);
                    log::warn!("telegram session file unreadable ({e}); kept as {} ({moved:?})", aside.display());
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                // Kept aside too; if even that fails, this session never writes over it.
                let aside = path.with_extension(format!("unreadable-{}", crate::inbox::now_ms()));
                let moved = std::fs::rename(&path, &aside);
                log::warn!("telegram session file couldn't be read ({e}); kept as {} ({moved:?})", aside.display());
                closed = moved.is_err();
            }
        }
        Self { data: Mutex::new(data), path, dirty: AtomicBool::new(false), closed: AtomicBool::new(closed) }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, SessionData> {
        self.data.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Writes the session if it changed since the last save.
    pub fn save(&self) {
        let _one = WRITING.lock().unwrap_or_else(|e| e.into_inner());
        if self.closed.load(Ordering::Acquire) || !self.dirty.swap(false, Ordering::AcqRel) {
            return;
        }
        let json = {
            let d = self.lock();
            serde_json::to_vec(&Saved {
                home_dc: d.home_dc,
                dc_options: d.dc_options.values().cloned().collect(),
                peers: d.peer_infos.values().cloned().collect(),
                updates: d.updates_state.clone(),
            })
        };
        let written = json.map_err(std::io::Error::other).and_then(|json| self.write(&json));
        if let Err(e) = written {
            log::warn!("telegram session not saved: {e}");
            self.changed(); // tried again with the next save
        }
    }

    /// The whole file replaced at once: written beside it, flushed, then renamed over it, so
    /// a crash leaves the old file or the new one, never half of one.
    /// Sealed with the device's data key, if any (at_rest.rs).
    fn write(&self, json: &[u8]) -> std::io::Result<()> {
        crate::at_rest::write_file(&self.path, json)
    }

    /// Forgets everything (log out).
    pub fn clear(&self) {
        let _one = WRITING.lock().unwrap_or_else(|e| e.into_inner());
        self.closed.store(true, Ordering::Release);
        *self.lock() = SessionData::default();
        let _ = std::fs::remove_file(&self.path);
    }

    fn changed(&self) {
        self.dirty.store(true, Ordering::Release);
    }
}

impl Session for FileSession {
    type Error = SessionError;

    fn home_dc_id(&self) -> Result<i32, SessionError> {
        Ok(self.lock().home_dc)
    }

    fn set_home_dc_id(&self, dc_id: i32) -> BoxFuture<'_, Result<(), SessionError>> {
        Box::pin(async move {
            self.lock().home_dc = dc_id;
            self.changed();
            self.save();
            Ok(())
        })
    }

    fn dc_option(&self, dc_id: i32) -> Result<Option<DcOption>, SessionError> {
        Ok(self.lock().dc_options.get(&dc_id).cloned())
    }

    fn set_dc_option(&self, dc_option: &DcOption) -> BoxFuture<'_, Result<(), SessionError>> {
        let dc_option = dc_option.clone();
        Box::pin(async move {
            self.lock().dc_options.insert(dc_option.id, dc_option);
            self.changed();
            self.save(); // holds the login key: written at once
            Ok(())
        })
    }

    fn peer(&self, peer: PeerId) -> BoxFuture<'_, Result<Option<PeerInfo>, SessionError>> {
        Box::pin(async move { Ok(self.lock().peer_infos.get(&peer).cloned()) })
    }

    fn cache_peer(&self, peer: PeerInfo) -> BoxFuture<'_, Result<(), SessionError>> {
        Box::pin(async move {
            self.lock().peer_infos.entry(peer.id()).or_insert_with(|| peer.clone()).extend_info(&peer);
            self.changed();
            Ok(())
        })
    }

    fn updates_state(&self) -> BoxFuture<'_, Result<UpdatesState, SessionError>> {
        Box::pin(async move { Ok(self.lock().updates_state.clone()) })
    }

    fn set_update_state(&self, update: UpdateState) -> BoxFuture<'_, Result<(), SessionError>> {
        Box::pin(async move {
            {
                let mut d = self.lock();
                match update {
                    UpdateState::All(s) => d.updates_state = s,
                    UpdateState::Primary { pts, date, seq } => {
                        d.updates_state.pts = pts;
                        d.updates_state.date = date;
                        d.updates_state.seq = seq;
                    }
                    UpdateState::Secondary { qts } => d.updates_state.qts = qts,
                    UpdateState::Channel { id, pts } => {
                        d.updates_state.channels.retain(|c| c.id != id);
                        d.updates_state.channels.push(ChannelState { id, pts });
                    }
                }
            }
            self.changed();
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("omni-tg-session-{name}-{}-{}", std::process::id(), crate::inbox::now_ms()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn saved_then_read_back() {
        let path = dir("ok").join("telegram.session.json");
        let s = FileSession::open(path.clone());
        s.lock().home_dc = 4;
        s.changed();
        s.save();
        assert!(!path.with_extension("tmp").exists());
        assert_eq!(FileSession::open(path.clone()).home_dc_id().unwrap(), 4);
        // Logged out: the file goes, and a late save doesn't bring it back.
        s.changed();
        s.clear();
        s.save();
        assert!(!path.exists());
    }

    #[test]
    fn unreadable_file_is_kept_aside() {
        let d = dir("bad");
        let path = d.join("telegram.session.json");
        std::fs::write(&path, b"{\"home_dc\": 2, \"dc_opt").unwrap();
        let s = FileSession::open(path.clone());
        assert_eq!(s.home_dc_id().unwrap(), SessionData::default().home_dc);
        let kept: Vec<_> = std::fs::read_dir(&d).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().contains("corrupt-")).collect();
        assert_eq!(kept.len(), 1);
        assert_eq!(std::fs::read(kept[0].path()).unwrap(), b"{\"home_dc\": 2, \"dc_opt");
    }
}
