//! Network changes on the desktop. The Android app hears them from the system; here the local
//! address of the default route is checked every 5 s, and a wake from sleep shows as the wall
//! clock running ahead of the monotonic one. Either resets the connections, whose sockets may
//! be dead without knowing it (and whose waits may have grown while offline).

use std::net::{IpAddr, UdpSocket};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use omnicore::Engine;

/// The address the default route leaves from. No packet is sent: connecting a UDP socket
/// only picks the route.
fn route_address() -> Option<IpAddr> {
    [("0.0.0.0:0", "1.1.1.1:443"), ("[::]:0", "[2606:4700:4700::1111]:443")].into_iter().find_map(|(local, remote)| {
        let s = UdpSocket::bind(local).ok()?;
        s.connect(remote).ok()?;
        s.local_addr().ok().map(|a| a.ip()).filter(|ip| !ip.is_unspecified())
    })
}

pub fn run(engine: Arc<Engine>) {
    std::thread::Builder::new()
        .name("netwatch".into())
        .spawn(move || {
            let mut last = route_address();
            let (mut mono, mut wall) = (Instant::now(), SystemTime::now());
            loop {
                std::thread::sleep(Duration::from_secs(5));
                let now = route_address();
                let woke = wall.elapsed().unwrap_or_default().saturating_sub(mono.elapsed()) > Duration::from_secs(30);
                (mono, wall) = (Instant::now(), SystemTime::now());
                let moved = now.is_some() && now != last;
                last = now;
                if moved || (woke && now.is_some()) {
                    log::info!("network: {}, connections reset", if moved { "changed" } else { "back from sleep" });
                    engine.reset_connections();
                }
            }
        })
        .expect("netwatch thread");
}
