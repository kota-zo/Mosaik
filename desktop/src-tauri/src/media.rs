//! `mosaik-media://`: pictures, videos and voice notes for the UI, resolved by the engine
//! (downloaded the first time) and served from disk with byte ranges (video seeking).
//!
//! The UI asks for `convertFileSrc(<engine media uri or https url>, "mosaik-media")`.

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use tauri::http::{Request, Response, StatusCode, header};
use tauri::{Manager, Runtime, UriSchemeContext, UriSchemeResponder};

use crate::engine::EngineSlot;

pub const SCHEME: &str = "mosaik-media";

/// Files outside the engine's folders the page may use: those the user picked in a dialog or
/// dropped on the window, and those the shell wrote for it. Kept as canonical paths.
fn picked() -> &'static std::sync::Mutex<std::collections::HashSet<std::path::PathBuf>> {
    static SET: std::sync::OnceLock<std::sync::Mutex<std::collections::HashSet<std::path::PathBuf>>> = std::sync::OnceLock::new();
    SET.get_or_init(Default::default)
}

/// A file the user chose (dialog, drop) or the shell wrote: the page may show and send it.
pub fn allow(path: &Path) {
    if let Ok(p) = std::fs::canonicalize(path) {
        picked().lock().unwrap_or_else(|e| e.into_inner()).insert(p);
    }
}

/// The engine's folders whose files the page may read: received media, caches, exports and
/// the transcription models. Never the data folder itself (databases, session files).
fn readable_dirs<R: Runtime>(app: &tauri::AppHandle<R>) -> Vec<PathBuf> {
    let d = crate::engine::data_dir(app);
    ["media", "cache", "export", "exports", "models"].iter().filter_map(|s| std::fs::canonicalize(d.join(s)).ok()).collect()
}

/// Whether the page may have the shell or the engine read this file.
pub fn may_read<R: Runtime>(app: &tauri::AppHandle<R>, path: &str) -> bool {
    let Ok(p) = std::fs::canonicalize(path) else { return false };
    if !p.is_file() {
        return false;
    }
    picked().lock().unwrap_or_else(|e| e.into_inner()).contains(&p) || readable_dirs(app).iter().any(|d| p.starts_with(d))
}

/// Engine methods only the shell calls (the page never needs them).
const SHELL_ONLY: &[&str] = &["link_set_vault_key"];

/// Checks the files an engine call from the page names: only files it may read (`may_read`),
/// so injected content can't have the engine send or post any other file of the computer.
pub fn check_engine_call<R: Runtime>(app: &tauri::AppHandle<R>, method: &str, args: &serde_json::Value) -> Result<(), String> {
    if SHELL_ONLY.contains(&method) {
        return Err(format!("{method} can't be called from the interface"));
    }
    // Its "path" is an address on the licence server, not a file.
    if method == "premium_request" {
        return Ok(());
    }
    fn files_named(v: &serde_json::Value) -> Vec<String> {
        ["path", "cover", "pcm", "model"].iter().filter_map(|k| v.get(*k).and_then(|p| p.as_str())).filter(|p| !p.is_empty()).map(str::to_string).collect()
    }
    let mut paths = files_named(args);
    // Paths inside JSON arguments: a carousel's photos, a story's picture and cover.
    for k in ["paths_json", "story_json"] {
        let Some(j) = args.get(k).and_then(|v| v.as_str()) else { continue };
        match serde_json::from_str::<serde_json::Value>(j).unwrap_or_default() {
            serde_json::Value::Array(list) => paths.extend(list.iter().filter_map(|p| p.as_str()).map(str::to_string)),
            v @ serde_json::Value::Object(_) => paths.extend(files_named(&v)),
            _ => {}
        }
    }
    match paths.iter().find(|p| !may_read(app, p)) {
        Some(p) => {
            log::warn!("{method}: refused a file the interface didn't get from the user: {p}");
            Err("This file can't be used. Pick it again.".into())
        }
        None => Ok(()),
    }
}

/// Picks files to send or post (the open dialog, run here so the page only gets what the
/// user chose). `extensions` empty: any file.
#[tauri::command]
pub async fn pick_files(app: tauri::AppHandle, multiple: bool, filter_name: Option<String>, extensions: Option<Vec<String>>) -> Result<Vec<String>, String> {
    use tauri_plugin_dialog::DialogExt;
    tauri::async_runtime::spawn_blocking(move || {
        let mut d = app.dialog().file();
        if let Some(w) = app.get_webview_window("main") {
            d = d.set_parent(&w);
        }
        let ext: Vec<String> = extensions.unwrap_or_default().into_iter().filter(|e| !e.is_empty() && e.chars().all(|c| c.is_ascii_alphanumeric())).collect();
        if !ext.is_empty() {
            let refs: Vec<&str> = ext.iter().map(String::as_str).collect();
            d = d.add_filter(filter_name.unwrap_or_else(|| "Files".into()), &refs);
        }
        let chosen = if multiple { d.blocking_pick_files().unwrap_or_default() } else { d.blocking_pick_file().into_iter().collect() };
        let mut out = Vec::new();
        for f in chosen {
            if let Ok(p) = f.into_path() {
                allow(&p);
                out.push(p.to_string_lossy().to_string());
            }
        }
        Ok(out)
    })
    .await
    .map_err(|e| e.to_string())?
}

fn mime_of(path: &str) -> &'static str {
    let ext = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "heic" => "image/heic",
        "avif" => "image/avif",
        "svg" => "image/svg+xml",
        "mp4" | "m4v" => "video/mp4",
        "mov" => "video/quicktime",
        "webm" => "video/webm",
        "mkv" => "video/x-matroska",
        "ogg" | "oga" | "opus" => "audio/ogg",
        "mp3" => "audio/mpeg",
        "m4a" | "aac" => "audio/mp4",
        "wav" => "audio/wav",
        "pdf" => "application/pdf",
        "json" => "application/json",
        "tgs" => "application/x-tgsticker",
        _ => "application/octet-stream",
    }
}

/// Files without an extension (the engine's cache): told apart by their first bytes.
fn sniff(head: &[u8]) -> Option<&'static str> {
    let starts = |p: &[u8]| head.starts_with(p);
    Some(if starts(b"\xFF\xD8\xFF") {
        "image/jpeg"
    } else if starts(b"\x89PNG") {
        "image/png"
    } else if starts(b"GIF8") {
        "image/gif"
    } else if head.len() > 12 && &head[0..4] == b"RIFF" && &head[8..12] == b"WEBP" {
        "image/webp"
    } else if head.len() > 12 && &head[0..4] == b"RIFF" && &head[8..12] == b"WAVE" {
        "audio/wav"
    } else if head.len() > 8 && &head[4..8] == b"ftyp" {
        if head.len() > 11 && (&head[8..11] == b"M4A" || &head[8..12] == b"M4B ") { "audio/mp4" } else { "video/mp4" }
    } else if starts(b"OggS") {
        "audio/ogg"
    } else if starts(b"\x1A\x45\xDF\xA3") {
        "video/webm"
    } else if starts(b"%PDF") {
        "application/pdf"
    } else if starts(b"ID3") || starts(b"\xFF\xFB") {
        "audio/mpeg"
    } else {
        return None;
    })
}

fn error(status: StatusCode, msg: &str) -> Response<Vec<u8>> {
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "text/plain")
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        .body(msg.as_bytes().to_vec())
        .unwrap()
}

fn serve(path: &str, range: Option<&str>) -> Response<Vec<u8>> {
    let Ok(mut f) = std::fs::File::open(path) else { return error(StatusCode::NOT_FOUND, "no file") };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    let mut head = [0u8; 16];
    let n = f.read(&mut head).unwrap_or(0);
    let mime = match mime_of(path) {
        "application/octet-stream" => sniff(&head[..n]).unwrap_or("application/octet-stream"),
        m => m,
    };
    let base = || {
        Response::builder()
            .header(header::CONTENT_TYPE, mime)
            .header(header::ACCEPT_RANGES, "bytes")
            .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
            .header(header::CACHE_CONTROL, "max-age=31536000, immutable")
            // Never run as a page (an SVG or a file of the network's choosing opened directly).
            .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
            .header(header::CONTENT_SECURITY_POLICY, "default-src 'none'; img-src data:; style-src 'unsafe-inline'; sandbox")
    };
    // "bytes=a-b", "bytes=a-": at most 4 MB a time, so a long video starts at once.
    if let Some(r) = range.and_then(|r| r.strip_prefix("bytes=")) {
        let (a, b) = r.split_once('-').unwrap_or((r, ""));
        let start: u64 = a.trim().parse().unwrap_or(0);
        if len == 0 || start >= len {
            return Response::builder()
                .status(StatusCode::RANGE_NOT_SATISFIABLE)
                .header(header::CONTENT_RANGE, format!("bytes */{len}"))
                .body(vec![])
                .unwrap();
        }
        let end = b.trim().parse::<u64>().unwrap_or(len - 1).min(len - 1).min(start + (4 << 20) - 1);
        let mut buf = vec![0u8; (end - start + 1) as usize];
        if f.seek(SeekFrom::Start(start)).is_err() || f.read_exact(&mut buf).is_err() {
            return error(StatusCode::INTERNAL_SERVER_ERROR, "read failed");
        }
        return base()
            .status(StatusCode::PARTIAL_CONTENT)
            .header(header::CONTENT_RANGE, format!("bytes {start}-{end}/{len}"))
            .header(header::CONTENT_LENGTH, buf.len())
            .body(buf)
            .unwrap();
    }
    // A large video or file asked whole: its first part only, as a range (the player asks for
    // the rest), never a whole file of gigabytes in memory.
    if len > (32 << 20) && !mime.starts_with("image/") {
        return serve(path, Some("bytes=0-"));
    }
    let mut buf = Vec::with_capacity(len as usize);
    if f.seek(SeekFrom::Start(0)).is_err() || f.read_to_end(&mut buf).is_err() {
        return error(StatusCode::INTERNAL_SERVER_ERROR, "read failed");
    }
    base().status(StatusCode::OK).header(header::CONTENT_LENGTH, buf.len()).body(buf).unwrap()
}

/// The address asked for: the path of `mosaik-media://localhost/<encoded>` or
/// `http://mosaik-media.localhost/<encoded>` (Windows), decoded.
fn target(req: &Request<Vec<u8>>) -> String {
    let p = req.uri().path().trim_start_matches('/');
    percent_encoding::percent_decode_str(p).decode_utf8_lossy().to_string()
}

pub fn handle<R: Runtime>(ctx: UriSchemeContext<'_, R>, req: Request<Vec<u8>>, responder: UriSchemeResponder) {
    let app = ctx.app_handle().clone();
    let uri = target(&req);
    let range = req.headers().get(header::RANGE).and_then(|v| v.to_str().ok()).map(str::to_string);
    // The engine may download the file first: off the webview's thread.
    tauri::async_runtime::spawn_blocking(move || {
        let Some(engine) = app.state::<EngineSlot>().get() else {
            return responder.respond(error(StatusCode::SERVICE_UNAVAILABLE, "engine not open"));
        };
        // Feed videos: streamed from the network's servers with its headers (seekable).
        if let Some(url) = uri.strip_prefix("remote:") {
            return responder.respond(proxy(&engine, url, range.as_deref()));
        }
        // Files the user picked (previews before sending) and those the engine wrote in its own
        // folder are passed as "file:" + path: only those (resolve), never any other file.
        let path = if uri.starts_with("file:") { resolve(&app, &uri) } else { engine.media_path(uri.clone()).map_err(|e| e.to_string()) };
        match path {
            Ok(p) => responder.respond(serve(&p, range.as_deref())),
            Err(e) => {
                log::debug!("media {uri}: {e}");
                responder.respond(error(StatusCode::NOT_FOUND, &e))
            }
        }
    });
}

fn resolve<R: Runtime>(app: &tauri::AppHandle<R>, uri: &str) -> Result<String, String> {
    if let Some(p) = uri.strip_prefix("file:") {
        // A file the user picked, or one in the engine's media folders (a Snap or a view-once
        // photo it decrypted for viewing, an export): nothing else on the disk.
        return if may_read(app, p) { Ok(p.to_string()) } else { Err("not a picked file".into()) };
    }
    let engine = app.state::<EngineSlot>().wait()?;
    engine.media_path(uri.to_string()).map_err(|e| e.to_string())
}

/// Files that run code when opened with the system's handler: shown in their folder instead.
fn runs_code(path: &str) -> bool {
    const EXT: &[&str] = &[
        "exe", "com", "bat", "cmd", "scr", "pif", "msi", "msix", "msixbundle", "appx", "appxbundle", "msp", "cpl", "hta", "jar",
        "js", "jse", "vbs", "vbe", "wsf", "wsh", "ps1", "psm1", "psd1", "lnk", "url", "reg", "inf", "scf", "application", "gadget",
        "chm", "dll", "sys", "iso", "img", "vhd", "vhdx", "library-ms", "settingcontent-ms", "desktop", "sh", "bash", "zsh", "csh",
        "run", "bin", "appimage", "deb", "rpm", "flatpakref", "py", "pyw", "pl", "rb", "command", "app", "dmg", "pkg",
    ];
    // Windows drops trailing dots and spaces: "a.bat." runs as "a.bat".
    let name = path.rsplit(['/', '\\']).next().unwrap_or("").trim_end_matches(['.', ' ']).to_ascii_lowercase();
    match name.rsplit_once('.') {
        Some((_, ext)) => EXT.contains(&ext),
        None => false,
    }
}

/// Opens a message's file with the computer's own app for it. A program or a script is never
/// run: its folder opens with it selected (answers false then).
#[tauri::command]
pub async fn media_open(app: tauri::AppHandle, uri: String) -> Result<bool, String> {
    use tauri_plugin_opener::OpenerExt;
    let a = app.clone();
    let path = tauri::async_runtime::spawn_blocking(move || resolve(&a, &uri)).await.map_err(|e| e.to_string())??;
    if runs_code(&path) {
        log::info!("not opening a file that runs code: {path}");
        app.opener().reveal_item_in_dir(&path).map_err(|e| e.to_string())?;
        return Ok(false);
    }
    app.opener().open_path(path, None::<&str>).map_err(|e| e.to_string())?;
    Ok(true)
}

/// Copies a message's file where the user chooses (Save as…, the dialog run here: the page
/// never names where to write). Answers whether it was saved.
#[tauri::command]
pub async fn media_save(app: tauri::AppHandle, uri: String, name: String) -> Result<bool, String> {
    use tauri_plugin_dialog::DialogExt;
    tauri::async_runtime::spawn_blocking(move || {
        let path = resolve(&app, &uri)?;
        let mut d = app.dialog().file().set_file_name(safe_name(&name, "file"));
        if let Some(w) = app.get_webview_window("main") {
            d = d.set_parent(&w);
        }
        let Some(dest) = d.blocking_save_file() else { return Ok(false) };
        let dest = dest.into_path().map_err(|e| e.to_string())?;
        std::fs::copy(&path, &dest).map(|_| true).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Shows the engine's data folder in the file manager (Settings → Storage).
#[tauri::command]
pub fn reveal_data_dir(app: tauri::AppHandle) -> Result<(), String> {
    use tauri_plugin_opener::OpenerExt;
    app.opener().reveal_item_in_dir(crate::engine::data_dir(&app)).map_err(|e| e.to_string())
}

/// A file name from a message (sender-chosen): no folders, no characters the system refuses.
fn safe_name(name: &str, fallback: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or("");
    let s: String = base.chars().map(|c| if c.is_control() || "<>:\"|?*".contains(c) { '_' } else { c }).collect();
    let s = s.trim().trim_start_matches('.').trim_end_matches(['.', ' ']).to_string();
    let s: String = s.chars().take(120).collect();
    if s.is_empty() { fallback.to_string() } else { s }
}

/// Writes bytes the UI holds (a pasted picture, a sticker, a story) to a file the engine can
/// send. The body is the raw bytes; `x-name` the file's name (percent-encoded).
#[tauri::command]
pub fn temp_file(app: tauri::AppHandle, request: tauri::ipc::Request<'_>) -> Result<String, String> {
    let tauri::ipc::InvokeBody::Raw(data) = request.body() else { return Err("raw body expected".into()) };
    let name = request.headers().get("x-name").and_then(|v| v.to_str().ok()).unwrap_or("file");
    let name = percent_encoding::percent_decode_str(name).decode_utf8_lossy().to_string();
    let dir = crate::engine::data_dir(&app).join("cache").join("outgoing");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let safe: String = safe_name(&name, "file").chars().map(|c| if c.is_alphanumeric() || c == '.' || c == '-' || c == '_' { c } else { '_' }).collect();
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let path = dir.join(format!("{stamp}-{safe}"));
    std::fs::write(&path, data).map_err(|e| e.to_string())?;
    allow(&path);
    Ok(path.to_string_lossy().to_string())
}

/// `host` is one of `domains` or under one of them (a whole label: never "evilinstagram.com").
fn feed_host(host: &str, domains: &[&str]) -> bool {
    domains.iter().any(|d| host == *d || host.strip_suffix(d).is_some_and(|h| h.ends_with('.')))
}

/// TikTok's CDNs: "*.tiktokcdn.com", "*.tiktokcdn-us.com", "*.tiktokcdn-eu.com"…
fn tiktok_cdn(host: &str) -> bool {
    let mut labels = host.rsplit('.');
    labels.next() == Some("com") && labels.next().is_some_and(|l| l == "tiktokcdn" || l.starts_with("tiktokcdn-"))
}

/// Streams an https video of Instagram's or TikTok's servers, passing the byte range on, with
/// the referrer (and for TikTok the cookie) they want, as the Android player does.
fn proxy(engine: &omnicore::Engine, url: &str, range: Option<&str>) -> Response<Vec<u8>> {
    let Ok(u) = url::Url::parse(url) else { return error(StatusCode::BAD_REQUEST, "bad url") };
    if u.scheme() != "https" {
        return error(StatusCode::BAD_REQUEST, "https only");
    }
    let host = u.host_str().unwrap_or_default().to_string();
    let tiktok = feed_host(&host, &["tiktok.com", "tiktokv.com", "tiktokv.us", "tiktokv.eu", "ibytedtos.com", "byteoversea.com"]) || tiktok_cdn(&host);
    let instagram = feed_host(&host, &["cdninstagram.com", "fbcdn.net", "instagram.com"]);
    if !tiktok && !instagram {
        return error(StatusCode::FORBIDDEN, "not a feed server");
    }
    static CLIENT: std::sync::OnceLock<reqwest::blocking::Client> = std::sync::OnceLock::new();
    let client = CLIENT.get_or_init(|| reqwest::blocking::Client::builder().timeout(std::time::Duration::from_secs(60)).build().unwrap());
    let mut req = client.get(u).header("Referer", if tiktok { "https://www.tiktok.com/" } else { "https://www.instagram.com/" });
    if tiktok && host.ends_with(".tiktok.com") {
        let cookie = engine.tiktok_video_cookie();
        if !cookie.is_empty() {
            req = req.header("Cookie", cookie);
        }
    }
    // At most 4 MB a time, as for local files.
    let r = match range.and_then(|r| r.strip_prefix("bytes=")) {
        Some(r) => {
            let (a, b) = r.split_once('-').unwrap_or((r, ""));
            let start: u64 = a.trim().parse().unwrap_or(0);
            let end = b.trim().parse::<u64>().ok().map(|e| e.min(start + (4 << 20) - 1)).unwrap_or(start + (4 << 20) - 1);
            format!("bytes={start}-{end}")
        }
        None => "bytes=0-4194303".to_string(),
    };
    req = req.header("Range", r);
    let resp = match req.send() {
        Ok(r) => r,
        Err(e) => return error(StatusCode::BAD_GATEWAY, &e.to_string()),
    };
    let status = StatusCode::from_u16(resp.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
    let mut b = Response::builder()
        .status(status)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        .header(header::CONTENT_TYPE, resp.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("video/mp4").to_string());
    if let Some(cr) = resp.headers().get("content-range").and_then(|v| v.to_str().ok()) {
        b = b.header(header::CONTENT_RANGE, cr.to_string());
    }
    match resp.bytes() {
        Ok(body) => b.header(header::CONTENT_LENGTH, body.len()).body(body.to_vec()).unwrap(),
        Err(e) => error(StatusCode::BAD_GATEWAY, &e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn programs_are_never_opened() {
        for p in ["/m/a.exe", "C:\\m\\Invoice.PDF.lnk", "/m/x.desktop", "/m/run.sh", "/m/a.bat.", "/m/setup.msi "] {
            assert!(runs_code(p), "{p}");
        }
        for p in ["/m/photo.jpg", "/m/doc.pdf", "/m/noext", "/m/archive.zip", "/m/.hidden"] {
            assert!(!runs_code(p), "{p}");
        }
    }

    #[test]
    fn file_names_from_messages_stay_names() {
        assert_eq!(safe_name("../../.bashrc", "file"), "bashrc");
        assert_eq!(safe_name("C:\\Windows\\evil.dll", "file"), "evil.dll");
        assert_eq!(safe_name("a<b>c:d|e?.txt", "file"), "a_b_c_d_e_.txt");
        assert_eq!(safe_name("", "file"), "file");
        assert_eq!(safe_name("...", "file"), "file");
    }

    #[test]
    fn feed_videos_come_only_from_the_networks() {
        assert!(feed_host("scontent.cdninstagram.com", &["cdninstagram.com"]));
        assert!(feed_host("instagram.com", &["instagram.com"]));
        assert!(!feed_host("evilcdninstagram.com", &["cdninstagram.com"]));
        assert!(!feed_host("cdninstagram.com.evil.net", &["cdninstagram.com"]));
        assert!(tiktok_cdn("v16m.tiktokcdn.com") && tiktok_cdn("v19.tiktokcdn-us.com"));
        assert!(!tiktok_cdn("tiktokcdn.evil.com") && !tiktok_cdn("eviltiktokcdn.com"));
    }
}
