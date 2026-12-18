//! Files only this user may read (tokens, keys, settings with API keys, limits, the audit log),
//! written whole or not at all: a temporary file made owner-only from the start, then renamed.

use std::io::Write;
use std::path::Path;

/// Creates `dir` (owner-only on Unix when it is new).
pub fn private_dir(dir: &Path) -> std::io::Result<()> {
    if dir.is_dir() {
        return Ok(());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)
    }
    #[cfg(not(unix))]
    std::fs::create_dir_all(dir)
}

/// Writes `body` to `file`, readable and writable by this user only.
pub fn write_private(file: &Path, body: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = file.parent() {
        private_dir(dir)?;
    }
    let name = file.file_name().and_then(|n| n.to_str()).unwrap_or("file");
    let mut r = [0u8; 6];
    let _ = getrandom::getrandom(&mut r);
    let tmp = file.with_file_name(format!(".{name}.{}.tmp", r.iter().map(|x| format!("{x:02x}")).collect::<String>()));
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let done = (|| {
        let mut f = o.open(&tmp)?;
        f.write_all(body)?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, file)
    })();
    if done.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    done
}

/// Runs `f` while holding `<dir>/<name>.lock` (other processes wait): a read, change and write
/// of a file that two processes could do at once.
pub fn locked<T>(dir: &Path, name: &str, f: impl FnOnce() -> T) -> std::io::Result<T> {
    private_dir(dir)?;
    let lock = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(dir.join(format!("{name}.lock")))?;
    lock.lock()?;
    let out = f();
    let _ = lock.unlock();
    Ok(out)
}

/// A private folder for passing audio and such (owner-only, under the system's temporary
/// folder): files there are made owner-only too (`temp_file`).
pub fn temp_dir() -> std::path::PathBuf {
    #[cfg(unix)]
    let who = format!("{}", unsafe_uid());
    #[cfg(not(unix))]
    let who = std::env::var("USERNAME").unwrap_or_default();
    let d = std::env::temp_dir().join(format!("mosaik-mcp-{who}"));
    let _ = private_dir(&d);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // Made by someone else, or opened up: not used.
        if std::fs::symlink_metadata(&d).is_ok_and(|m| m.file_type().is_symlink() || m.permissions().mode() & 0o077 != 0) {
            let alt = std::env::temp_dir().join(format!("mosaik-mcp-{who}-{}", std::process::id()));
            let _ = private_dir(&alt);
            return alt;
        }
    }
    d
}

#[cfg(unix)]
fn unsafe_uid() -> u32 {
    use std::os::unix::fs::MetadataExt;
    // The owner of the home folder: this user (no libc call needed).
    std::env::var_os("HOME").and_then(|h| std::fs::metadata(h).ok()).map_or(0, |m| m.uid())
}

/// A new owner-only file name in `temp_dir()` (the caller removes it).
pub fn temp_file(prefix: &str, ext: &str) -> std::path::PathBuf {
    let mut r = [0u8; 8];
    let _ = getrandom::getrandom(&mut r);
    temp_dir().join(format!("{prefix}-{}.{ext}", r.iter().map(|x| format!("{x:02x}")).collect::<String>()))
}

#[cfg(test)]
mod tests {
    #[test]
    fn private_and_whole() {
        let d = std::env::temp_dir().join(format!("mosaik-fsx-{}", std::process::id()));
        let f = d.join("sub").join("secret");
        super::write_private(&f, b"one").unwrap();
        super::write_private(&f, b"two").unwrap();
        assert_eq!(std::fs::read(&f).unwrap(), b"two");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&f).unwrap().permissions().mode() & 0o777, 0o600);
            assert_eq!(std::fs::metadata(d.join("sub")).unwrap().permissions().mode() & 0o777, 0o700);
        }
        assert_eq!(std::fs::read_dir(d.join("sub")).unwrap().count(), 1);
        let _ = std::fs::remove_dir_all(&d);
    }
}
