//! For Premium's page: this computer's trial identity (the plans and prices are asked by the
//! engine, `premium_request`).

/// This computer, for a free trial (one per computer, as one per phone on Android): a hash of
/// the system's machine ID, never the ID itself.
#[tauri::command]
pub fn trial_device() -> Result<String, String> {
    use sha2::{Digest, Sha256};
    let id = machine_id().ok_or("this computer has no machine ID")?;
    let d = Sha256::digest(format!("mosaik-trial:{}", id.trim()).as_bytes());
    Ok(d.iter().map(|b| format!("{b:02x}")).collect())
}

#[cfg(not(windows))]
fn machine_id() -> Option<String> {
    ["/etc/machine-id", "/var/lib/dbus/machine-id"].iter().find_map(|p| std::fs::read_to_string(p).ok()).filter(|s| !s.trim().is_empty())
}

#[cfg(windows)]
fn machine_id() -> Option<String> {
    use std::os::windows::process::CommandExt;
    // CREATE_NO_WINDOW: no console flashing up. The system's own reg.exe, by its full path
    // (never one found in the app's folder or on PATH).
    let root = std::env::var_os("SystemRoot").map(std::path::PathBuf::from).unwrap_or_else(|| r"C:\Windows".into());
    let out = std::process::Command::new(root.join("System32").join("reg.exe"))
        .args(["query", r"HKLM\SOFTWARE\Microsoft\Cryptography", "/v", "MachineGuid"])
        .creation_flags(0x0800_0000)
        .output()
        .ok()?;
    String::from_utf8_lossy(&out.stdout).lines().find(|l| l.contains("MachineGuid")).and_then(|l| l.split_whitespace().last().map(str::to_string))
}
