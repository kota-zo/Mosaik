//! What carries the encrypted messages between two paired devices: a TCP connection on the
//! same network, or a WebSocket through the relay (which only forwards bytes).
//!
//! TCP frames are a 2-byte big-endian length and the bytes. Over the relay, one binary
//! WebSocket message is one frame; text messages come from the relay itself: "peer" when the
//! other device joined the room, "gone" when it left.

use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_websockets::{MaybeTlsStream, Message, WebSocketStream};

pub enum Frame {
    Data(Vec<u8>),
    /// The relay says the other device is in the room.
    Peer,
    /// The relay says the other device left.
    Gone,
    /// The relay's answer to `ping`.
    Pong,
}

pub enum Pipe {
    Tcp { s: TcpStream, buf: Vec<u8> },
    Ws(Box<WebSocketStream<MaybeTlsStream<TcpStream>>>),
}

pub type Io<T> = Result<T, String>;

fn e(x: impl std::fmt::Display) -> String {
    x.to_string()
}

impl Pipe {
    pub fn via(&self) -> &'static str {
        match self {
            Pipe::Tcp { .. } => "lan",
            Pipe::Ws(_) => "relay",
        }
    }

    pub fn tcp(s: TcpStream) -> Pipe {
        let _ = s.set_nodelay(true);
        Pipe::Tcp { s, buf: Vec::new() }
    }

    pub async fn connect_tcp(addr: &str, timeout: Duration) -> Io<Pipe> {
        let s = tokio::time::timeout(timeout, TcpStream::connect(addr)).await.map_err(|_| "timed out".to_string())?.map_err(e)?;
        Ok(Pipe::tcp(s))
    }

    /// Joins a room of the relay (`wss://host/link/<room>?r=<side>`, side "pc" or "phone").
    pub async fn connect_relay(base: &str, room: &str, side: &str) -> Io<Pipe> {
        let url = format!("{}/link/{room}?r={side}", base.trim_end_matches('/'));
        let uri: http::Uri = url.parse().map_err(e)?;
        let builder = tokio_websockets::ClientBuilder::from_uri(uri);
        let (ws, _) = tokio::time::timeout(Duration::from_secs(15), builder.connect()).await.map_err(|_| "relay timed out".to_string())?.map_err(e)?;
        Ok(Pipe::Ws(Box::new(ws)))
    }

    pub async fn send(&mut self, data: &[u8]) -> Io<()> {
        match self {
            Pipe::Tcp { s, .. } => {
                let len = u16::try_from(data.len()).map_err(|_| "frame too long".to_string())?;
                let mut out = Vec::with_capacity(data.len() + 2);
                out.extend_from_slice(&len.to_be_bytes());
                out.extend_from_slice(data);
                s.write_all(&out).await.map_err(e)
            }
            Pipe::Ws(ws) => ws.send(Message::binary(data.to_vec())).await.map_err(e),
        }
    }

    /// Over the relay, asks whether it is still there (it answers "pong" by itself, without
    /// waking the room).
    pub async fn ping(&mut self) -> Io<()> {
        match self {
            Pipe::Tcp { .. } => Ok(()),
            Pipe::Ws(ws) => ws.send(Message::text("ping")).await.map_err(e),
        }
    }

    /// The next frame; None once the connection closed. Cancel-safe (used in `select!`).
    pub async fn recv(&mut self) -> Io<Option<Frame>> {
        match self {
            Pipe::Tcp { s, buf } => loop {
                if buf.len() >= 2 {
                    let len = u16::from_be_bytes([buf[0], buf[1]]) as usize;
                    if buf.len() >= 2 + len {
                        let frame = buf[2..2 + len].to_vec();
                        buf.drain(..2 + len);
                        return Ok(Some(Frame::Data(frame)));
                    }
                }
                if s.read_buf(buf).await.map_err(e)? == 0 {
                    return Ok(None);
                }
            },
            Pipe::Ws(ws) => loop {
                let Some(m) = ws.next().await else { return Ok(None) };
                let m = m.map_err(e)?;
                if m.is_binary() {
                    return Ok(Some(Frame::Data(m.as_payload().to_vec())));
                }
                if let Some(t) = m.as_text() {
                    match t {
                        "peer" => return Ok(Some(Frame::Peer)),
                        "gone" => return Ok(Some(Frame::Gone)),
                        "pong" => return Ok(Some(Frame::Pong)),
                        _ => {}
                    }
                }
                if m.is_close() {
                    return Ok(None);
                }
            },
        }
    }

    /// The next data frame, within a time (handshakes).
    pub async fn recv_data(&mut self, timeout: Duration) -> Io<Vec<u8>> {
        let t = tokio::time::Instant::now() + timeout;
        loop {
            match tokio::time::timeout_at(t, self.recv()).await {
                Err(_) => return Err("the other device did not answer".into()),
                Ok(Err(x)) => return Err(x),
                Ok(Ok(None)) => return Err("the connection closed".into()),
                Ok(Ok(Some(Frame::Data(d)))) => return Ok(d),
                Ok(Ok(Some(Frame::Gone))) => return Err("the other device left".into()),
                Ok(Ok(Some(Frame::Peer | Frame::Pong))) => {}
            }
        }
    }

    /// Over the relay, waits until the other device is in the room (at once over TCP).
    pub async fn wait_peer(&mut self, timeout: Duration) -> Io<()> {
        if matches!(self, Pipe::Tcp { .. }) {
            return Ok(());
        }
        let t = tokio::time::Instant::now() + timeout;
        loop {
            match tokio::time::timeout_at(t, self.recv()).await {
                Err(_) => return Err("the other device is not on the relay".into()),
                Ok(Err(x)) => return Err(x),
                Ok(Ok(None)) => return Err("the relay closed".into()),
                Ok(Ok(Some(Frame::Peer))) => return Ok(()),
                Ok(Ok(Some(_))) => {}
            }
        }
    }
}

/// This machine's address on its local network (the route to the internet; nothing is sent).
pub fn lan_ip() -> Option<std::net::IpAddr> {
    let s = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect("1.1.1.1:80").ok()?;
    let ip = s.local_addr().ok()?.ip();
    (!ip.is_loopback() && !ip.is_unspecified()).then_some(ip)
}
