//! Signing in on a web page rather than in the terminal or the chat: the connection page
//! (connect.rs), served by this process for a link of its own, on this computer (127.0.0.1, the
//! browser opens on it) or on the local network (a phone on the same Wi-Fi, through a QR code).
//! One page server per process and kind, started when first needed.

use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use crate::server::Server;

/// A page opened for one sign-in.
pub struct Page {
    pub url: String,
    /// The link's id (connect::state).
    pub link: String,
    pub minutes: u64,
    pub lan: bool,
}

const MINUTES: u64 = 30;

/// A page server running in this process: its port, and whether it still runs (its runtime may
/// have ended since: a CLI command makes one per sign-in).
type Running = (u16, Arc<AtomicBool>);
/// The page servers: on 127.0.0.1, on the network.
static PORTS: Mutex<(Option<Running>, Option<Running>)> = Mutex::new((None, None));

/// Clears its flag when the server's task ends or is dropped with its runtime.
struct Alive(Arc<AtomicBool>);
impl Drop for Alive {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

/// This computer's address on the local network (the interface that leads out; nothing is sent).
pub fn lan_ip() -> Option<IpAddr> {
    let s = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect("192.0.2.1:9").or_else(|_| s.connect("8.8.8.8:53")).ok()?;
    let ip = s.local_addr().ok()?.ip();
    (!ip.is_loopback() && !ip.is_unspecified()).then_some(ip)
}

/// Starts the page server of this kind if it isn't running yet; its port. Within a Tokio runtime.
async fn ensure(server: &Server, dir: &Path, lan: bool) -> Result<u16, String> {
    {
        let g = PORTS.lock().unwrap();
        if let Some((p, alive)) = if lan { &g.1 } else { &g.0 }
            && alive.load(Ordering::SeqCst)
        {
            return Ok(*p);
        }
    }
    let addr: SocketAddr = if lan { ([0, 0, 0, 0], 0).into() } else { ([127, 0, 0, 1], 0).into() };
    let listener = tokio::net::TcpListener::bind(addr).await.map_err(|e| format!("can't open the sign-in page ({e})"))?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let alive = Arc::new(AtomicBool::new(true));
    let guard = Alive(alive.clone());
    let (server, dir) = (server.clone(), dir.to_path_buf());
    tokio::spawn(async move {
        let _guard = guard;
        crate::http::serve_page(server, dir, listener).await;
    });
    let mut g = PORTS.lock().unwrap();
    if lan { g.1 = Some((port, alive)) } else { g.0 = Some((port, alive)) }
    Ok(port)
}

/// A sign-in page for `network` (None: the user picks), valid 30 minutes and once.
/// `owner`: made by the user themselves (the page shows their accounts, connects several).
pub async fn open(server: &Server, dir: PathBuf, network: Option<&str>, lan: bool, owner: bool) -> Result<Page, String> {
    let host = if lan {
        lan_ip().ok_or("this computer isn't on a local network (Wi-Fi or Ethernet): open the page on this computer instead")?.to_string()
    } else {
        "127.0.0.1".to_string()
    };
    let label = if lan { "phone on the local network" } else { "this computer" };
    // The port first: no link made for a page that can't be served.
    let port = ensure(server, &dir, lan).await?;
    let (token, link) = crate::connect::create(&dir, network, MINUTES, label)?;
    if owner {
        crate::connect::make_owner(&dir, &link.id, lan);
    }
    Ok(Page { url: format!("http://{host}:{port}/connect/{token}"), link: link.id, minutes: MINUTES, lan })
}

/// The user's own page for their phone, from the page on this computer. Its type written out:
/// the page server serves the page that calls it (a recursive future otherwise).
pub fn open_phone(server: Server, dir: PathBuf, network: Option<String>) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Page, String>> + Send>> {
    Box::pin(async move { open(&server, dir, network.as_deref(), true, true).await })
}

/// Opens a page in the user's browser (false when none could be started).
pub fn open_browser(url: &str) -> bool {
    // No display on Linux: nothing can open (xdg-open would still start, and fail quietly).
    if cfg!(all(unix, not(target_os = "macos"))) && std::env::var_os("DISPLAY").is_none_or(|v| v.is_empty()) && std::env::var_os("WAYLAND_DISPLAY").is_none_or(|v| v.is_empty()) {
        return false;
    }
    let tries: &[(&str, &[&str])] = if cfg!(target_os = "macos") {
        &[("open", &[])]
    } else if cfg!(windows) {
        &[("cmd", &["/C", "start", ""])]
    } else {
        &[("xdg-open", &[]), ("gio", &["open"])]
    };
    tries.iter().any(|(cmd, pre)| {
        std::process::Command::new(cmd).args(*pre).arg(url).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn().is_ok()
    })
}
