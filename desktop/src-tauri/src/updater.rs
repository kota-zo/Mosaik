//! Signed updates from the public GitHub releases (kota-zo/Mosaik), as the Android app finds its
//! own: the newest release is looked up in the list (pre-releases included for a beta build),
//! and its `latest.json` asset is the update manifest (tools/desktop-update-manifest.py writes
//! it). The updater plugin then downloads the installer for this system and checks its
//! signature against the public key built into tauri.conf.json (minisign): an installer that
//! isn't signed with Mosaik's key is refused.
//!
//! Nothing installs by itself: a downloaded update waits until the user chooses to restart.

use std::sync::Mutex;

use serde::Serialize;
use tauri::utils::config::BundleType;
use tauri::{AppHandle, Manager};
use tauri_plugin_updater::{Update, UpdaterExt};

const REPO: &str = "kota-zo/Mosaik";
/// The update manifest's name among a release's files.
pub const MANIFEST: &str = "latest.json";

/// An update downloaded and checked, waiting for the user to restart.
#[derive(Default)]
pub struct Pending(Mutex<Option<(Update, Vec<u8>)>>);

#[derive(Serialize, Clone)]
pub struct Ready {
    version: String,
    notes: String,
}

#[derive(Serialize)]
pub struct Status {
    /// This install can update itself (else its package manager or store updates it).
    supported: bool,
    /// An update waits for a restart.
    ready: Option<Ready>,
}

/// The public key built in (tauri.conf.json, `plugins.updater.pubkey`): empty in builds made
/// without it (tests, development), which then never update themselves.
fn pubkey(app: &AppHandle) -> String {
    app.config().plugins.0.get("updater").and_then(|u| u.get("pubkey")).and_then(|k| k.as_str()).unwrap_or("").trim().to_string()
}

/// Whether this install updates itself: with a key built in, and only as an installer the
/// updater can run again: Windows' installers, an AppImage, or a .deb/.rpm that the system's
/// package manager really installed (not one unpacked by another, such as the AUR package,
/// which pacman updates).
pub fn supported(app: &AppHandle) -> bool {
    if pubkey(app).is_empty() || cfg!(debug_assertions) {
        return false;
    }
    match tauri::utils::platform::bundle_type() {
        Some(BundleType::Nsis | BundleType::Msi) => cfg!(windows),
        Some(BundleType::AppImage) => std::env::var_os("APPIMAGE").is_some(),
        Some(BundleType::Deb) => std::path::Path::new("/var/lib/dpkg/info/mosaik.list").exists(),
        Some(BundleType::Rpm) => std::process::Command::new("rpm")
            .args(["-q", "--quiet", "mosaik"])
            .status()
            .is_ok_and(|s| s.success()),
        _ => false,
    }
}

/// Compares versions as semver does (the Android app's `GitHubUpdater.isNewer`): `1.2.0` >
/// `1.0.0`, `1.0.0` > `1.0.0-beta.3`, `1.0.0-beta.10` > `1.0.0-beta.9`, any > `1.0.0-test`.
pub fn is_newer(remote: &str, local: &str) -> bool {
    fn clean(v: &str) -> &str {
        v.trim().trim_start_matches(['v', 'V'])
    }
    fn base(v: &str) -> Vec<u64> {
        clean(v).split('-').next().unwrap_or("").split('.').map(|p| p.parse().unwrap_or(0)).collect()
    }
    fn pre(v: &str) -> Vec<&str> {
        clean(v).split_once('-').map(|(_, p)| p.split('.').filter(|s| !s.is_empty()).collect()).unwrap_or_default()
    }
    let (r, l) = (base(remote), base(local));
    for i in 0..r.len().max(l.len()) {
        let (a, b) = (r.get(i).copied().unwrap_or(0), l.get(i).copied().unwrap_or(0));
        if a != b {
            return a > b;
        }
    }
    let (rp, lp) = (pre(remote), pre(local));
    // Same base: a release is newer than any pre-release of it.
    if rp.is_empty() || lp.is_empty() {
        return rp.is_empty() && !lp.is_empty();
    }
    for i in 0..rp.len().max(lp.len()) {
        let Some(a) = rp.get(i) else { return false };
        let Some(b) = lp.get(i) else { return true };
        if a == b {
            continue;
        }
        return match (a.parse::<u64>(), b.parse::<u64>()) {
            (Ok(x), Ok(y)) => x > y,
            (Ok(_), Err(_)) => false,
            (Err(_), Ok(_)) => true,
            // "test" builds are below everything published.
            _ if b.eq_ignore_ascii_case("test") => true,
            _ if a.eq_ignore_ascii_case("test") => false,
            _ => a > b,
        };
    }
    false
}

/// From GitHub's list of releases (newest first, as `/releases` gives it): the newest one,
/// newer than `current`, that carries an update manifest; its version and the manifest's
/// address. A beta is offered betas and releases; a release only releases.
pub fn pick(list: &serde_json::Value, current: &str) -> Option<(String, String)> {
    let beta = current.to_ascii_lowercase().contains("-beta");
    let mut best: Option<(String, String)> = None;
    for r in list.as_array()? {
        if r["draft"] == true || (!beta && r["prerelease"] == true) {
            continue;
        }
        let version = r["tag_name"].as_str().unwrap_or("").trim_start_matches(['v', 'V']).to_string();
        if version.is_empty() {
            continue;
        }
        let prefix = format!("https://github.com/{REPO}/releases/download/");
        let Some(url) = r["assets"].as_array().into_iter().flatten().find_map(|a| {
            let url = a["browser_download_url"].as_str()?;
            (a["name"] == MANIFEST && url.starts_with(&prefix)).then(|| url.to_string())
        }) else {
            continue;
        };
        if best.as_ref().is_none_or(|(v, _)| is_newer(&version, v)) {
            best = Some((version, url));
        }
    }
    best.filter(|(v, _)| is_newer(v, current))
}

/// The newest release's manifest, when it is newer than this version.
fn newest(current: &str) -> Result<Option<(String, String)>, String> {
    let client = reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .user_agent(format!("Mosaik/{current}"))
        .build()
        .map_err(|e| e.to_string())?;
    let res = client
        .get(format!("https://api.github.com/repos/{REPO}/releases?per_page=15"))
        .header("Accept", "application/vnd.github+json")
        .send()
        .map_err(|_| "Could not check for updates".to_string())?;
    match res.status().as_u16() {
        // No release published yet (or the repository isn't public yet).
        404 => return Ok(None),
        403 | 429 => return Err("GitHub is busy, try again in a while.".into()),
        s if !(200..300).contains(&s) => return Err("Could not check for updates".into()),
        _ => {}
    }
    let list: serde_json::Value = serde_json::from_str(&res.text().map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    Ok(pick(&list, current))
}

/// Whether this install updates itself, and the update waiting for a restart.
#[tauri::command]
pub fn update_status(app: AppHandle) -> Status {
    let ready = app.state::<Pending>().0.lock().ok().and_then(|p| {
        p.as_ref().map(|(u, _)| Ready { version: u.version.clone(), notes: u.body.clone().unwrap_or_default() })
    });
    Status { supported: supported(&app), ready }
}

/// Looks for a newer version; when there is one, downloads it and checks its signature, then
/// answers it (it installs only through `update_install`). None: this is the latest.
#[tauri::command]
pub async fn update_check(app: AppHandle) -> Result<Option<Ready>, String> {
    if !supported(&app) {
        return Err("This version of Mosaik is updated where it was installed from.".into());
    }
    if let Some((u, _)) = app.state::<Pending>().0.lock().map_err(|e| e.to_string())?.as_ref() {
        return Ok(Some(Ready { version: u.version.clone(), notes: u.body.clone().unwrap_or_default() }));
    }
    let current = app.package_info().version.to_string();
    let found = tauri::async_runtime::spawn_blocking(move || newest(&current)).await.map_err(|e| e.to_string())??;
    let Some((_, manifest)) = found else { return Ok(None) };
    let url = url::Url::parse(&manifest).map_err(|e| e.to_string())?;
    let updater = app.updater_builder().endpoints(vec![url]).map_err(|e| e.to_string())?.build().map_err(|e| e.to_string())?;
    let Some(update) = updater.check().await.map_err(|e| {
        log::warn!("update check: {e}");
        "Could not check for updates".to_string()
    })?
    else {
        return Ok(None);
    };
    // The download is checked against the built-in key before it is kept.
    let bytes = update.download(|_, _| {}, || {}).await.map_err(|e| {
        log::warn!("update download: {e}");
        "Download failed".to_string()
    })?;
    let ready = Ready { version: update.version.clone(), notes: update.body.clone().unwrap_or_default() };
    log::info!("update {} downloaded and verified", ready.version);
    *app.state::<Pending>().0.lock().map_err(|e| e.to_string())? = Some((update, bytes));
    Ok(Some(ready))
}

/// Installs the update the user chose to restart for, then starts the new version.
#[tauri::command]
pub fn update_install(app: AppHandle) -> Result<(), String> {
    let pending = app.state::<Pending>().0.lock().map_err(|e| e.to_string())?.take();
    let Some((update, bytes)) = pending else { return Err("Could not check for updates".into()) };
    // Checked once more before it runs.
    update.install(&bytes).map_err(|e| {
        log::error!("update install: {e}");
        "The update could not be installed.".to_string()
    })?;
    if let Some(engine) = app.state::<crate::engine::EngineSlot>().get() {
        engine.stop();
    }
    app.restart();
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn versions_compare_as_semver() {
        assert!(is_newer("1.2.0", "1.0.0"));
        assert!(is_newer("v1.0.0", "1.0.0-beta.3"));
        assert!(is_newer("1.0.0-beta.10", "1.0.0-beta.9"));
        assert!(is_newer("1.0.0-beta.1", "1.0.0-test"));
        assert!(!is_newer("1.0.0-beta.3", "1.0.0"));
        assert!(!is_newer("1.0.0", "1.0.0"));
        assert!(!is_newer("0.9.9", "1.0.0-beta.1"));
    }

    fn release(tag: &str, pre: bool, manifest: bool) -> serde_json::Value {
        let mut assets = vec![json!({ "name": "mosaik.apk", "browser_download_url": format!("https://github.com/{REPO}/releases/download/{tag}/mosaik.apk") })];
        if manifest {
            assets.push(json!({ "name": MANIFEST, "browser_download_url": format!("https://github.com/{REPO}/releases/download/{tag}/latest.json") }));
        }
        json!({ "tag_name": tag, "draft": false, "prerelease": pre, "assets": assets })
    }

    #[test]
    fn picks_the_newest_release_with_a_manifest() {
        let list = json!([release("v1.1.0-beta.1", true, true), release("v1.0.1", false, false), release("v1.0.0", false, true)]);
        // A release build: no pre-release, and only releases with a manifest.
        assert_eq!(pick(&list, "0.9.0").map(|p| p.0), Some("1.0.0".into()));
        // A beta: betas too.
        assert_eq!(pick(&list, "1.0.0-beta.4").map(|p| p.0), Some("1.1.0-beta.1".into()));
        // Up to date.
        assert_eq!(pick(&list, "1.1.0-beta.1"), None);
    }

    #[test]
    fn manifests_only_from_the_repository() {
        let mut r = release("v2.0.0", false, true);
        r["assets"][1]["browser_download_url"] = json!("https://example.com/latest.json");
        assert_eq!(pick(&json!([r]), "1.0.0"), None);
    }
}
