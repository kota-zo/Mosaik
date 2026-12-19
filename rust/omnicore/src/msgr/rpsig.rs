//! The call signalling socket: `wss://gateway.messenger.com/ws/rpsignaling`, as messenger.com's
//! pages keep it open (facebook.com's use `gateway.facebook.com` with their own app ID).
//!
//! The DGW framing of `dgw.rs`: one stream (0) opened with `{}` and answered `{"code":200}`;
//! every data frame carries one MW message (`mw.rs`) in the unified stream's envelope, asks
//! for an ack, and is acked. Calls ring on every endpoint holding this socket (web tabs,
//! phones, us); the first to JOIN takes the call and the others get a DISMISS.

use std::sync::Arc;
use std::sync::atomic::{AtomicU16, Ordering};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use tokio::sync::mpsc;
use tokio_websockets::Message as WsMessage;

use super::dgw;
use super::mw::{self, Message};

/// Where a session's signalling socket is.
pub struct Endpoint {
    pub host: &'static str,
    pub origin: &'static str,
    pub app_id: &'static str,
    /// x-dgw-authtype: "1:0" Facebook/Messenger cookies, "6:0" Instagram's.
    pub auth: &'static str,
    /// MW messages in the unified stream's envelope (Messenger), or bare (Instagram).
    pub unified: bool,
    /// For the logs.
    pub name: &'static str,
}

pub const MESSENGER: Endpoint = Endpoint { host: "gateway.messenger.com", origin: "https://www.messenger.com", app_id: super::session::APP_ID, auth: "1:0", unified: true, name: "messenger" };
/// facebook.com's pages (seen on a lab account, Nov. 2026).
pub const FACEBOOK: Endpoint = Endpoint { host: "gateway.facebook.com", origin: "https://www.facebook.com", app_id: "2220391788200892", auth: "1:0", unified: true, name: "facebook" };

/// instagram.com's: its DGW app ID comes from the page (`DGWWebConfig.appId`).
pub fn instagram(app_id: &str) -> Endpoint {
    Endpoint { host: "gateway.instagram.com", origin: "https://www.instagram.com", app_id: Box::leak(app_id.to_string().into_boxed_str()), auth: "6:0", unified: false, name: "instagram" }
}

/// The socket's path, with the parameters the web pages send (auth type 1:0: the cookies).
pub fn path(app_id: &str, fbid: &str, logging_id: &str, device: &str, region: Option<&str>) -> String {
    path_for(&Endpoint { app_id: Box::leak(app_id.to_string().into_boxed_str()), ..MESSENGER }, fbid, logging_id, device, region)
}

pub fn path_for(ep: &Endpoint, fbid: &str, logging_id: &str, device: &str, region: Option<&str>) -> String {
    let (app_id, auth) = (ep.app_id, ep.auth);
    let mut p = format!(
        "/ws/rpsignaling?x-dgw-appid={app_id}&x-dgw-appversion=0&x-dgw-authtype={auth}&x-dgw-version=5&x-dgw-uuid={fbid}\
         &x-dgw-tier=prod&x-dgw-loggingid={logging_id}"
    );
    if let Some(r) = region {
        p.push_str(&format!("&x-dgw-regionhint={r}"));
    }
    p.push_str(&format!("&x-dgw-deviceid={device}&x-dgw-app-stream-group=group1"));
    if ep.unified {
        p.push_str("&x-dgw-app-useUnifiedStream=true");
    }
    p
}

/// A connected signalling socket. Clones share it; it closes when the last is dropped or on
/// `close`.
#[derive(Clone)]
pub struct Signaling {
    tx: mpsc::UnboundedSender<Vec<u8>>,
    seq: Arc<AtomicU16>,
    unified: bool,
    name: &'static str,
    /// MQTT instead of the DGW socket: messages go out as PUBLISH on this topic, their payload
    /// zlib-compressed when the bool says so.
    mqtt: Option<(&'static str, bool)>,
}

/// The MQTT topic of call signalling requests and replies (ZenonSignalingConstants).
pub const MQTT_RTC_TOPIC: &str = "/t_rtc_multi";

impl Signaling {
    /// Signalling over an MQTT connection whose writer takes whole MQTT packets on `tx`.
    pub fn mqtt(tx: mpsc::UnboundedSender<Vec<u8>>, name: &'static str) -> Self {
        Self::mqtt_on(tx, name, MQTT_RTC_TOPIC, false)
    }

    /// Signalling over an MQTT connection that names `/t_rtc_multi` by another topic (the
    /// Android app's MQTToT numbers its topics) and may want its payloads compressed.
    pub fn mqtt_on(tx: mpsc::UnboundedSender<Vec<u8>>, name: &'static str, topic: &'static str, zlib: bool) -> Self {
        Signaling { tx, seq: Arc::new(AtomicU16::new(1)), unified: false, name, mqtt: Some((topic, zlib)) }
    }

    pub fn is_mqtt(&self) -> bool {
        self.mqtt.is_some()
    }

    pub fn send(&self, m: &Message) -> Result<(), String> {
        let seq = self.seq.fetch_add(1, Ordering::SeqCst) & 0x7fff;
        log::info!("{} call: → {}{}", self.name, m.summary(), if self.mqtt.is_some() { " (MQTT)" } else { "" });
        if let Some((topic, zlib)) = self.mqtt {
            return self.tx.send(mqtt_rtc_publish(topic, seq % 0x7fff + 1, &m.encode(), zlib)).map_err(|_| "the MQTT connection is closed".to_string());
        }
        let body = if self.unified { mw::wrap(m) } else { m.encode() };
        self.tx.send(dgw::data(0, seq, &body)).map_err(|_| "the signalling socket is closed".to_string())
    }

    pub fn close(&self) {
        let _ = self.tx.send(Vec::new());
    }

    pub fn is_closed(&self) -> bool {
        self.tx.is_closed()
    }
}

/// Opens the socket and its stream; the messages the server sends come on the receiver, which
/// ends when the socket does.
pub async fn open(ep: &Endpoint, cookies: &str, ua: &str, fbid: &str, device: &str, region: Option<&str>) -> Result<(Signaling, mpsc::UnboundedReceiver<Message>), String> {
    let p = path_for(ep, fbid, &crate::instagram::uuid4(), device, region);
    let mut ws = dgw::connect(ep.host, &p, ep.origin, cookies, ua).await?;
    ws.send(WsMessage::binary(dgw::frame(dgw::T_OPEN, 0, b"{}"))).await.map_err(|e| e.to_string())?;
    let opened = tokio::time::timeout(Duration::from_secs(15), async {
        while let Some(msg) = ws.next().await {
            let msg = msg.map_err(|e| e.to_string())?;
            if msg.is_close() {
                return Err(format!("closed by the gateway {:?}", msg.as_close()));
            }
            for f in dgw::frames(&msg.as_payload()[..]) {
                if f.kind == dgw::T_OPEN {
                    let v: serde_json::Value = serde_json::from_slice(f.body).unwrap_or_default();
                    return if v["code"].as_i64() == Some(200) { Ok(()) } else { Err(format!("stream refused (code {})", v["code"])) };
                }
            }
        }
        Err("the gateway closed".to_string())
    })
    .await
    .map_err(|_| "no answer to the stream request".to_string())?;
    opened?;
    let (tx, rx) = mpsc::unbounded_channel();
    let (events, events_rx) = mpsc::unbounded_channel();
    let name = ep.name;
    tokio::spawn(async move {
        match io_loop(ws, rx, events, name).await {
            Ok(()) => log::info!("{name} call: signalling socket closed"),
            Err(e) => log::warn!("{name} call: signalling socket ended: {e}"),
        }
    });
    Ok((Signaling { tx, seq: Arc::new(AtomicU16::new(1)), unified: ep.unified, name: ep.name, mqtt: None }, events_rx))
}

/// How long a gateway socket may stay silent (its pongs included) before it counts as dead.
const SILENCE: Duration = Duration::from_secs(90);

async fn io_loop(mut ws: dgw::Ws, mut rx: mpsc::UnboundedReceiver<Vec<u8>>, events: mpsc::UnboundedSender<Message>, name: &'static str) -> Result<(), String> {
    let mut ping = tokio::time::interval(Duration::from_secs(25));
    ping.tick().await;
    // Nothing received (not even a pong) for this long: the socket is dead. Checked on
    // each ping, since a read timeout restarted by every ping would never fire.
    let mut last_rx = tokio::time::Instant::now();
    loop {
        tokio::select! {
            out = rx.recv() => match out {
                Some(b) if !b.is_empty() => ws.send(WsMessage::binary(b)).await.map_err(|e| e.to_string())?,
                _ => {
                    let _ = ws.close().await;
                    return Ok(());
                }
            },
            _ = ping.tick() => {
                if last_rx.elapsed() > SILENCE {
                    return Err("no answer from the gateway".into());
                }
                ws.send(WsMessage::binary(vec![dgw::T_PING])).await.map_err(|e| e.to_string())?;
            }
            msg = ws.next() => {
                last_rx = tokio::time::Instant::now();
                let Some(msg) = msg else { return Ok(()) };
                let msg = msg.map_err(|e| e.to_string())?;
                if msg.is_close() {
                    return Err(format!("closed by the gateway {:?}", msg.as_close()));
                }
                if !msg.is_binary() {
                    continue;
                }
                let mut replies = Vec::new();
                for f in dgw::frames(&msg.as_payload()[..]) {
                    match f.kind {
                        dgw::T_PING => replies.push(vec![dgw::T_PONG]),
                        dgw::T_DATA => {
                            let Some((seq, want_ack, body)) = f.data() else { continue };
                            if want_ack {
                                replies.push(dgw::ack(f.stream, seq));
                            }
                            match mw::unwrap(body) {
                                Ok(m) => {
                                    log::info!("{name} call: ← {}", m.summary());
                                    let _ = events.send(m);
                                }
                                Err(e) => log::info!("{name} call: data frame of {} bytes not read: {e}", body.len()),
                            }
                        }
                        _ => {}
                    }
                }
                for r in replies {
                    ws.send(WsMessage::binary(r)).await.map_err(|e| e.to_string())?;
                }
            }
        }
    }
}

/// Opens the signalling as the Android app does: an HTTP/2 POST to `url` whose request body
/// carries our DGW frames and whose answer carries the server's (the app's DGW streams, seen in
/// mautrix-meta, AGPL, facts only). Same messages and frames as the WebSocket; the server's data
/// frames may be extended ones (`dgw::T_XDATA`) and may arrive cut between pieces.
pub async fn open_http(client: &wreq::Client, url: &str, headers: &[(&'static str, String)], name: &'static str) -> Result<(Signaling, mpsc::UnboundedReceiver<Message>), String> {
    let (tx, rx) = mpsc::unbounded_channel::<Vec<u8>>();
    // An empty piece is `close`: the request body ends.
    let body = futures_util::stream::unfold(rx, |mut rx| async move {
        match rx.recv().await {
            Some(b) if !b.is_empty() => Some((Ok::<_, std::io::Error>(b), rx)),
            _ => None,
        }
    });
    // The client's request timeout would cut a stream that lives for hours.
    let mut rb = client.post(url).timeout(Duration::from_secs(24 * 3600)).body(wreq::Body::wrap_stream(body));
    for (k, v) in headers {
        rb = rb.header(*k, v.as_str());
    }
    tx.send(dgw::frame(dgw::T_OPEN, 0, b"{}")).map_err(|e| e.to_string())?;
    let resp = tokio::time::timeout(Duration::from_secs(20), rb.send()).await.map_err(|_| "no answer from the gateway".to_string())?.map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Err(format!("the gateway refused the stream (HTTP {})", resp.status().as_u16()));
    }
    let mut stream = resp.bytes_stream();
    let mut buf: Vec<u8> = Vec::new();
    // The stream's answer comes first: "200".
    let opened = tokio::time::timeout(Duration::from_secs(15), async {
        while let Some(chunk) = stream.next().await {
            buf.extend_from_slice(&chunk.map_err(|e| e.to_string())?);
            let (frames, used) = dgw::complete_frames(&buf);
            let answer = frames.iter().find(|f| f.kind == dgw::T_OPEN).map(|f| f.body.to_vec());
            buf.drain(..used);
            if let Some(a) = answer {
                let code = String::from_utf8_lossy(&a).trim_matches(|c| c == '"' || c == '{' || c == '}').to_string();
                return if code.contains("200") { Ok(()) } else { Err(format!("stream refused ({code})")) };
            }
        }
        Err("the gateway closed".to_string())
    })
    .await
    .map_err(|_| "no answer to the stream request".to_string())?;
    opened?;
    let (events, events_rx) = mpsc::unbounded_channel();
    let sig = Signaling { tx: tx.clone(), seq: Arc::new(AtomicU16::new(1)), unified: false, name, mqtt: None };
    tokio::spawn(async move {
        let mut ping = tokio::time::interval(Duration::from_secs(10));
        ping.tick().await;
        let mut last_rx = tokio::time::Instant::now();
        let end: Result<(), String> = loop {
            tokio::select! {
                _ = ping.tick() => {
                    if last_rx.elapsed() > SILENCE {
                        break Err("no answer from the gateway".into());
                    }
                    if tx.send(vec![dgw::T_PING]).is_err() {
                        break Ok(());
                    }
                }
                chunk = stream.next() => {
                    last_rx = tokio::time::Instant::now();
                    let chunk = match chunk {
                        Some(Ok(c)) => c,
                        Some(Err(e)) => break Err(e.to_string()),
                        None => break Ok(()),
                    };
                    buf.extend_from_slice(&chunk);
                    let (frames, used) = dgw::complete_frames(&buf);
                    for f in &frames {
                        match f.kind {
                            dgw::T_PING => { let _ = tx.send(vec![dgw::T_PONG]); }
                            dgw::T_DATA | dgw::T_XDATA => {
                                let Some((seq, want_ack, body)) = f.data() else { continue };
                                if want_ack {
                                    let _ = tx.send(dgw::ack(f.stream, seq));
                                }
                                match mw::unwrap(body) {
                                    Ok(m) => {
                                        log::info!("{name} call: ← {}", m.summary());
                                        let _ = events.send(m);
                                    }
                                    Err(e) => log::info!("{name} call: data frame of {} bytes not read: {e}", body.len()),
                                }
                            }
                            dgw::T_DRAIN | dgw::T_DEAUTH | dgw::T_END => log::info!("{name} call: the gateway ends the stream (frame {})", f.kind),
                            _ => {}
                        }
                    }
                    buf.drain(..used);
                }
            }
        };
        let _ = tx.send(Vec::new());
        match end {
            Ok(()) => log::info!("{name} call: signalling stream closed"),
            Err(e) => log::warn!("{name} call: signalling stream ended: {e}"),
        }
    });
    Ok((sig, events_rx))
}

/// A call message as an MQTT PUBLISH at QoS 1: topic, packet ID, then an empty MQTT Thrift
/// header and the MW message, the two compressed together when `zlib`.
pub fn mqtt_rtc_publish(topic: &str, packet_id: u16, message: &[u8], zlib: bool) -> Vec<u8> {
    let mut payload = Vec::with_capacity(message.len() + 1);
    payload.push(0);
    payload.extend_from_slice(message);
    if zlib {
        use std::io::Write as _;
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        let _ = z.write_all(&payload);
        payload = z.finish().unwrap_or_default();
    }
    let mut b = Vec::with_capacity(topic.len() + payload.len() + 4);
    b.extend_from_slice(&(topic.len() as u16).to_be_bytes());
    b.extend_from_slice(topic.as_bytes());
    b.extend_from_slice(&packet_id.to_be_bytes());
    b.extend_from_slice(&payload);
    mqtt_packet(0x32, &b)
}

/// An MQTT packet: its type and flags, the remaining length (varint), the body.
pub fn mqtt_packet(type_flags: u8, body: &[u8]) -> Vec<u8> {
    let mut out = vec![type_flags];
    let mut n = body.len();
    loop {
        let mut d = (n % 128) as u8;
        n /= 128;
        if n > 0 {
            d |= 0x80;
        }
        out.push(d);
        if n == 0 {
            break;
        }
    }
    out.extend_from_slice(body);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_matches_the_web_pages() {
        let p = path("772021112871879", "100", "L", "D", None);
        assert_eq!(
            p,
            "/ws/rpsignaling?x-dgw-appid=772021112871879&x-dgw-appversion=0&x-dgw-authtype=1:0&x-dgw-version=5&x-dgw-uuid=100\
             &x-dgw-tier=prod&x-dgw-loggingid=L&x-dgw-deviceid=D&x-dgw-app-stream-group=group1&x-dgw-app-useUnifiedStream=true"
        );
        assert!(path("1", "2", "3", "4", Some("ODN")).contains("&x-dgw-regionhint=ODN&x-dgw-deviceid=4"));
    }

    #[test]
    fn a_message_frame_is_an_acked_envelope() {
        let mut s = mw::Session::new("ROOM:1", "", "");
        let m = s.request(mw::HANGUP, mw::B_HANGUP_REQUEST, Some(mw::hangup_request(mw::HANGUP_CALL)));
        let f = dgw::data(0, 3, &mw::wrap(&m));
        let frames = dgw::frames(&f);
        let (seq, ack, body) = frames[0].data().unwrap();
        assert_eq!((frames[0].stream, seq, ack), (0, 3, true));
        assert_eq!(mw::unwrap(body).unwrap(), m);
    }
}
