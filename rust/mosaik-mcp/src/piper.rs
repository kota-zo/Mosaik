//! A voice that runs on this computer, for Linux (macOS and Windows have their own): piper and
//! one voice per language, downloaded once into the data folder (`mosaik-mcp voice install`),
//! each file checked by its SHA-256 before it is kept.

use std::path::{Path, PathBuf};

const PIPER_URL: &str = "https://github.com/rhasspy/piper/releases/download/2023.11.14-2/";
/// (architecture, file, size, sha256).
const PIPER: [(&str, &str, u64, &str); 2] = [
    ("x86_64", "piper_linux_x86_64.tar.gz", 26_460_462, "a50cb45f355b7af1f6d758c1b360717877ba0a398cc8cbe6d2a7a3a26e225992"),
    ("aarch64", "piper_linux_aarch64.tar.gz", 26_004_717, "fea0fd2d87c54dbc7078d0f878289f404bd4d6eea6e7444a77835d1537ab88eb"),
];

const VOICES_URL: &str = "https://huggingface.co/rhasspy/piper-voices/resolve/v1.0.0/";
/// (language, path, name, model size, model sha256, config size, config sha256). Voices whose
/// recordings allow any use (CC BY 4.0: SIWIS for French, LibriTTS-R for English), not the
/// research-only ones.
const VOICES: [(&str, &str, &str, u64, &str, u64, &str); 2] = [
    ("fr", "fr/fr_FR/siwis/medium/", "fr_FR-siwis-medium", 63_201_294, "641d1ab097da2b81128c076810edb052b385decc8be3381814802a64a73baf99", 4875, "39479916c2db192b5ac9764daddd0c744d83e023ad890c6976c0633ae4df8959"),
    ("en", "en/en_US/libritts_r/medium/", "en_US-libritts_r-medium", 78_580_914, "10bb85e071d616fcf4071f369f1799d0491492ab3c5d552ec19fb548fac13195", 20_123, "b471dc60d2d8335e819c393d196d6fbf792817f40051257b269878505bc9afb3"),
];

/// The languages there is a voice for.
pub const LANGS: [&str; 2] = ["fr", "en"];

fn root(data: &Path) -> PathBuf {
    data.join("voice").join("piper")
}

fn exe(data: &Path) -> PathBuf {
    root(data).join("piper").join("piper")
}

fn model(data: &Path, name: &str) -> PathBuf {
    root(data).join("voices").join(format!("{name}.onnx"))
}

/// Installed voices, by language.
fn voices(data: &Path) -> Vec<(&'static str, PathBuf)> {
    VOICES.iter().map(|v| (v.0, model(data, v.2))).filter(|(_, m)| m.exists() && m.with_extension("onnx.json").exists()).collect()
}

/// piper and at least one voice are here.
pub fn ready(data: &Path) -> bool {
    cfg!(target_os = "linux") && exe(data).exists() && !voices(data).is_empty()
}

/// piper and the voice for `language` ("fr-FR", "fr", "" …): its own, else English, else any.
pub fn for_language(data: &Path, language: &str) -> Option<(PathBuf, PathBuf)> {
    let all = voices(data);
    let want = language.get(..2).unwrap_or("").to_lowercase();
    let m = all.iter().find(|(l, _)| *l == want).or_else(|| all.iter().find(|(l, _)| *l == "en")).or(all.first())?;
    Some((exe(data), m.1.clone()))
}

/// Downloads piper (once) and the voices for `langs`, each checked; nothing half-installed is kept.
pub fn install(data: &Path, langs: &[&str]) -> Result<(), String> {
    if !cfg!(target_os = "linux") {
        return Err("This computer has its own voice (macOS, Windows): nothing to install.".into());
    }
    let arch = std::env::consts::ARCH;
    let (_, file, size, sha) = PIPER.iter().find(|p| p.0 == arch).ok_or_else(|| format!("No piper build for {arch} here: install espeak-ng (apt install espeak-ng), or set a voice with an API (the voice tool)."))?;
    let root = root(data);
    crate::fsx::private_dir(data).and_then(|_| crate::fsx::private_dir(&data.join("voice"))).and_then(|_| crate::fsx::private_dir(&root)).map_err(|e| e.to_string())?;
    fn checksum(what: &'static str) -> impl Fn(String) -> String {
        move |e| if e == "checksum" { format!("{what} downloaded doesn't match its checksum: not kept.") } else { e }
    }
    if !exe(data).exists() {
        let tar = root.join(file);
        crate::calls::fetch_checked(&format!("{PIPER_URL}{file}"), *size, sha, &tar).map_err(checksum("piper"))?;
        // Unpacked beside, then moved in place: a failed unpack leaves nothing behind.
        let fresh = root.join("piper.new");
        let _ = std::fs::remove_dir_all(&fresh);
        std::fs::create_dir_all(&fresh).map_err(|e| e.to_string())?;
        let out = std::process::Command::new("tar").arg("xzf").arg(&tar).arg("-C").arg(&fresh).arg("--no-same-owner").output().map_err(|e| format!("tar: {e}"))?;
        let _ = std::fs::remove_file(&tar);
        if !out.status.success() || !fresh.join("piper").join("piper").exists() {
            let _ = std::fs::remove_dir_all(&fresh);
            return Err(format!("piper couldn't be unpacked: {}", String::from_utf8_lossy(&out.stderr).trim()));
        }
        let _ = std::fs::remove_dir_all(root.join("piper"));
        std::fs::rename(fresh.join("piper"), root.join("piper")).map_err(|e| e.to_string())?;
        let _ = std::fs::remove_dir_all(&fresh);
    }
    let vdir = root.join("voices");
    std::fs::create_dir_all(&vdir).map_err(|e| e.to_string())?;
    for l in langs {
        let Some((_, path, name, msize, msha, csize, csha)) = VOICES.iter().find(|v| v.0 == *l) else { return Err(format!("No voice for {l}: {}.", LANGS.join(", "))) };
        let (m, c) = (model(data, name), model(data, name).with_extension("onnx.json"));
        if !c.exists() {
            crate::calls::fetch_checked(&format!("{VOICES_URL}{path}{name}.onnx.json"), *csize, csha, &c).map_err(checksum("The voice's settings"))?;
        }
        if !m.exists() {
            crate::calls::fetch_checked(&format!("{VOICES_URL}{path}{name}.onnx"), *msize, msha, &m).map_err(checksum("The voice"))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_voice_for_each_language() {
        let d = std::env::temp_dir().join(format!("mosaik-piper-{}", std::process::id()));
        assert!(!super::ready(&d) && super::for_language(&d, "fr").is_none(), "nothing installed");
        std::fs::create_dir_all(super::exe(&d).parent().unwrap()).unwrap();
        std::fs::write(super::exe(&d), b"").unwrap();
        std::fs::create_dir_all(d.join("voice/piper/voices")).unwrap();
        // Only English installed: French text is read by the English voice rather than not at all.
        std::fs::write(super::model(&d, "en_US-libritts_r-medium"), b"").unwrap();
        std::fs::write(super::model(&d, "en_US-libritts_r-medium").with_extension("onnx.json"), b"").unwrap();
        assert_eq!(super::ready(&d), cfg!(target_os = "linux"));
        assert!(super::for_language(&d, "fr-FR").unwrap().1.ends_with("en_US-libritts_r-medium.onnx"));
        // A model without its settings isn't a voice.
        std::fs::write(super::model(&d, "fr_FR-siwis-medium"), b"").unwrap();
        assert!(super::for_language(&d, "fr").unwrap().1.ends_with("en_US-libritts_r-medium.onnx"));
        std::fs::write(super::model(&d, "fr_FR-siwis-medium").with_extension("onnx.json"), b"").unwrap();
        assert!(super::for_language(&d, "fr").unwrap().1.ends_with("fr_FR-siwis-medium.onnx"));
        std::fs::remove_dir_all(&d).unwrap();
    }
}
