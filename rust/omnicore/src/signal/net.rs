//! Signal's chat connection: a WebSocket to chat.signal.org (TLS pinned to Signal's own root
//! certificate) that carries HTTP-like requests both ways, framed as WebSocketMessage protobufs:
//! { type = 1 (1 request, 2 response), request = 2 { verb 1, path 2, body 3, id 4, headers 5 },
//!   response = 3 { id 1, status 2, message 3, body 4, headers 5 } }.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use futures_util::{SinkExt, StreamExt};
use tokio::sync::{mpsc, oneshot};
use tokio_websockets::{ClientBuilder, Message as WsMessage};

use super::crypto::Res;
use crate::tt::pb;

pub const HOST: &str = "chat.signal.org";
pub const PROVISIONING_PATH: &str = "/v1/websocket/provisioning/";
pub const CHAT_PATH: &str = "/v1/websocket/";

const ROOTS: [&[u8]; 2] = [include_bytes!("signal-root.der"), include_bytes!("signal-root-ed25519.der")];

/// TLS that trusts Signal's roots only (its servers' certificates come from its own CA).
pub fn tls_config() -> Arc<rustls::ClientConfig> {
    let mut roots = rustls::RootCertStore::empty();
    for der in ROOTS {
        // The Ed25519 root may not parse as a trust anchor everywhere; the RSA one does.
        let _ = roots.add(rustls::pki_types::CertificateDer::from(der.to_vec()));
    }
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("TLS versions")
        .with_root_certificates(roots)
        .with_no_client_auth();
    Arc::new(config)
}

/// HTTPS to Signal's other hosts (storage, CDNs): Signal's roots added to the usual ones.
pub fn http_client() -> reqwest::Client {
    let mut b = reqwest::Client::builder().timeout(Duration::from_secs(60)).user_agent(crate::client_id::signal_user_agent());
    for der in ROOTS {
        if let Ok(c) = reqwest::Certificate::from_der(der) {
            b = b.add_root_certificate(c);
        }
    }
    b.build().expect("http client")
}

/// HTTPS for a large download (a transferred history): no overall time limit, only a stall.
pub fn download_client() -> reqwest::Client {
    let mut b = reqwest::Client::builder().connect_timeout(Duration::from_secs(30)).read_timeout(Duration::from_secs(60)).user_agent(crate::client_id::signal_user_agent());
    for der in ROOTS {
        if let Ok(c) = reqwest::Certificate::from_der(der) {
            b = b.add_root_certificate(c);
        }
    }
    b.build().expect("http client")
}

/// One HTTPS client for the CDNs (kept: each new one loads the roots again).
pub fn shared_http() -> reqwest::Client {
    static C: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
    C.get_or_init(http_client).clone()
}

pub fn basic_auth(user: &str, password: &str) -> String {
    format!("Basic {}", base64::engine::general_purpose::STANDARD.encode(format!("{user}:{password}")))
}

#[derive(Debug, Clone, Default)]
pub struct Request {
    pub id: u64,
    pub verb: String,
    pub path: String,
    pub body: Vec<u8>,
    pub headers: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct Response {
    pub status: u32,
    pub message: String,
    pub body: Vec<u8>,
    #[allow(dead_code)]
    pub headers: Vec<String>,
}

impl Response {
    pub fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }
    pub fn json(&self) -> serde_json::Value {
        serde_json::from_slice(&self.body).unwrap_or(serde_json::Value::Null)
    }
    pub fn check(self, what: &str) -> Res<Response> {
        if self.ok() {
            Ok(self)
        } else {
            Err(format!("{what}: HTTP {} {}", self.status, self.message))
        }
    }
}

pub fn encode_request(r: &Request) -> Vec<u8> {
    let mut req = Vec::new();
    pb::bytes(&mut req, 1, r.verb.as_bytes());
    pb::bytes(&mut req, 2, r.path.as_bytes());
    if !r.body.is_empty() {
        pb::bytes(&mut req, 3, &r.body);
    }
    pb::num(&mut req, 4, r.id);
    for h in &r.headers {
        pb::bytes(&mut req, 5, h.as_bytes());
    }
    let mut out = Vec::new();
    pb::num(&mut out, 1, 1);
    pb::bytes(&mut out, 2, &req);
    out
}

pub fn encode_response(id: u64, status: u32, message: &str) -> Vec<u8> {
    let mut resp = Vec::new();
    pb::num(&mut resp, 1, id);
    pb::num(&mut resp, 2, u64::from(status));
    pb::bytes(&mut resp, 3, message.as_bytes());
    let mut out = Vec::new();
    pb::num(&mut out, 1, 2);
    pb::bytes(&mut out, 3, &resp);
    out
}

pub enum Frame {
    Request(Request),
    Response(u64, Response),
}

pub fn decode(b: &[u8]) -> Option<Frame> {
    let m = pb::Msg::parse(b);
    match m.num(1) {
        1 => {
            let r = m.msg(2);
            Some(Frame::Request(Request {
                id: r.num(4),
                verb: r.str(1),
                path: r.str(2),
                body: r.bytes(3).to_vec(),
                headers: r.all(5).into_iter().map(|h| String::from_utf8_lossy(h).into_owned()).collect(),
            }))
        }
        2 => {
            let r = m.msg(3);
            Some(Frame::Response(r.num(1), Response {
                status: r.num(2) as u32,
                message: r.str(3),
                body: r.bytes(4).to_vec(),
                headers: r.all(5).into_iter().map(|h| String::from_utf8_lossy(h).into_owned()).collect(),
            }))
        }
        _ => None,
    }
}

/// An open chat connection: requests out (answered by id), the server's requests in.
#[derive(Clone)]
pub struct Conn {
    out: mpsc::UnboundedSender<WsMessage>,
    pending: Arc<Mutex<HashMap<u64, oneshot::Sender<Response>>>>,
    next: Arc<AtomicU64>,
}

impl Conn {
    pub async fn request(&self, verb: &str, path: &str, body: Option<&serde_json::Value>, headers: &[String]) -> Res<Response> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let mut h: Vec<String> = headers.to_vec();
        let body = body.map(|b| b.to_string().into_bytes()).unwrap_or_default();
        if !body.is_empty() && !h.iter().any(|x| x.to_ascii_lowercase().starts_with("content-type:")) {
            h.push("content-type:application/json".into());
        }
        self.request_raw(Request { id, verb: verb.into(), path: path.into(), body, headers: h }).await
    }

    pub async fn request_raw(&self, mut r: Request) -> Res<Response> {
        if r.id == 0 {
            r.id = self.next.fetch_add(1, Ordering::Relaxed);
        }
        let (tx, rx) = oneshot::channel();
        self.pending.lock().unwrap().insert(r.id, tx);
        self.out.send(WsMessage::binary(encode_request(&r))).map_err(|_| "Signal connection closed".to_string())?;
        match tokio::time::timeout(Duration::from_secs(45), rx).await {
            Ok(Ok(resp)) => Ok(resp),
            Ok(Err(_)) => Err("Signal connection closed".into()),
            Err(_) => {
                self.pending.lock().unwrap().remove(&r.id);
                Err(format!("Signal: no answer to {} {}", r.verb, r.path))
            }
        }
    }

    /// Answers one of the server's requests (200 acknowledges a delivered message).
    pub fn respond(&self, id: u64, status: u32) {
        let _ = self.out.send(WsMessage::binary(encode_response(id, status, if status == 200 { "OK" } else { "Error" })));
    }

    pub fn close(&self) {
        let _ = self.out.send(WsMessage::close(None, ""));
    }

    /// Resolves once the connection's writer has stopped: closed by us, or the socket failed.
    pub async fn closed(&self) {
        self.out.closed().await
    }

    pub fn is_open(&self) -> bool {
        !self.out.is_closed()
    }
}

/// Opens wss://chat.signal.org{path}; `auth` is the Authorization header's value. The server's
/// requests come out of the receiver; it ends when the connection does.
pub async fn connect(path: &str, auth: Option<&str>) -> Res<(Conn, mpsc::UnboundedReceiver<Request>)> {
    let connector = tokio_websockets::Connector::Rustls(tokio_rustls::TlsConnector::from(tls_config()));
    let hv = |s: &str| http::HeaderValue::from_str(s).map_err(|e| e.to_string());
    let mut b = ClientBuilder::new()
        .uri(&format!("wss://{HOST}{path}"))
        .map_err(|e| e.to_string())?
        .connector(&connector)
        .limits(tokio_websockets::Limits::default().max_payload_len(Some(8 << 20)))
        .add_header(http::header::USER_AGENT, hv(&crate::client_id::signal_user_agent())?)
        .map_err(|e| e.to_string())?
        .add_header(http::HeaderName::from_static("x-signal-agent"), hv(crate::client_id::SIGNAL_AGENT)?)
        .map_err(|e| e.to_string())?;
    if let Some(a) = auth {
        b = b.add_header(http::header::AUTHORIZATION, hv(a)?).map_err(|e| e.to_string())?;
    }
    let (ws, resp) = tokio::time::timeout(Duration::from_secs(30), b.connect())
        .await
        .map_err(|_| "Signal: connection timed out".to_string())?
        .map_err(|e| format!("Signal connection: {e}"))?;
    let _ = resp;
    let (mut sink, mut stream) = ws.split();
    let (out_tx, mut out_rx) = mpsc::unbounded_channel::<WsMessage>();
    let (in_tx, in_rx) = mpsc::unbounded_channel::<Request>();
    let pending: Arc<Mutex<HashMap<u64, oneshot::Sender<Response>>>> = Arc::default();
    let conn = Conn { out: out_tx.clone(), pending: pending.clone(), next: Arc::new(AtomicU64::new(1)) };

    // Writer, with a WebSocket ping every 30 s (Signal closes quiet connections).
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(30));
        tick.tick().await;
        loop {
            tokio::select! {
                m = out_rx.recv() => {
                    let Some(m) = m else { break };
                    let closing = m.is_close();
                    if sink.send(m).await.is_err() || closing {
                        break;
                    }
                }
                _ = tick.tick() => {
                    if sink.send(WsMessage::ping(Vec::<u8>::new())).await.is_err() {
                        break;
                    }
                }
            }
        }
        let _ = sink.close().await;
    });
    // Reader: responses to their waiters, requests to the receiver. Silence for 90 s (no
    // pong, no frame) counts as a dead connection.
    tokio::spawn(async move {
        loop {
            let next = tokio::time::timeout(Duration::from_secs(90), stream.next()).await;
            let msg = match next {
                Ok(Some(Ok(m))) => m,
                _ => break,
            };
            if msg.is_close() {
                break;
            }
            if !msg.is_binary() {
                continue;
            }
            match decode(msg.as_payload()) {
                Some(Frame::Response(id, r)) => {
                    if let Some(tx) = pending.lock().unwrap().remove(&id) {
                        let _ = tx.send(r);
                    }
                }
                Some(Frame::Request(r)) => {
                    if in_tx.send(r).is_err() {
                        break;
                    }
                }
                None => {}
            }
        }
        // Waiters get "closed"; the writer stops with the channel.
        pending.lock().unwrap().clear();
        drop(out_tx);
    });
    Ok((conn, in_rx))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_round_trip() {
        let r = Request { id: 7, verb: "PUT".into(), path: "/v1/devices/link".into(), body: b"{}".to_vec(), headers: vec!["a:b".into()] };
        let Some(Frame::Request(d)) = decode(&encode_request(&r)) else { panic!() };
        assert_eq!((d.id, d.verb.as_str(), d.path.as_str(), d.body.as_slice(), d.headers.len()), (7, "PUT", "/v1/devices/link", &b"{}"[..], 1));
        let Some(Frame::Response(id, resp)) = decode(&encode_response(9, 200, "OK")) else { panic!() };
        assert_eq!((id, resp.status, resp.message.as_str()), (9, 200, "OK"));
    }

    #[test]
    fn pinned_roots_load() {
        let mut roots = rustls::RootCertStore::empty();
        assert!(roots.add(rustls::pki_types::CertificateDer::from(ROOTS[0].to_vec())).is_ok());
        let _ = tls_config();
    }
}
