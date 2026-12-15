//! Meta's DGW gateway framing, as messenger.com uses it on `gateway.messenger.com/ws/lightspeed`.
//!
//! The same binary records as Instagram's realtime (`ig/rt.rs`):
//!
//! - `[type: u8][stream: u16 LE][length: u24 LE][body]`; ping (9) and pong (10) are one byte;
//! - 15 opens a stream (body: JSON headers, `{}` for Lightspeed), answered `{"code":200}`;
//! - 13 carries data: `[seq: u16 LE, high bit = ack wanted]` then the payload; on Lightspeed the
//!   payload is the JSON itself (Instagram wraps it in a Thrift struct);
//! - 12 acknowledges a data frame by its seq;
//! - 3 (drain) is the server asking us to go: `[3][length: u24 LE = 1][reason]`, no stream. The
//!   connection is about to be closed, so we reconnect at once;
//! - 4 (deauth) is one byte, like ping; 14 (end of a stream) is `[14][stream: u16 LE]`.
//!
//! Lightspeed opens one stream per request: the answer comes on that stream, and sync streams
//! (one per database) stay open and receive the database's later changes there.


pub const T_DRAIN: u8 = 3;
pub const T_DEAUTH: u8 = 4;
pub const T_PING: u8 = 9;
pub const T_PONG: u8 = 10;
pub const T_ACK: u8 = 12;
pub const T_DATA: u8 = 13;
pub const T_END: u8 = 14;
pub const T_OPEN: u8 = 15;
/// A data frame with one more header byte, its content type, after the seq: what the app's
/// HTTP/2 streams send (seen in mautrix-meta, AGPL, facts only).
pub const T_XDATA: u8 = 17;

pub type Ws = crate::chrome_net::Ws;

pub fn frame(kind: u8, stream: u16, body: &[u8]) -> Vec<u8> {
    let n = body.len() as u32;
    let mut f = vec![kind, stream as u8, (stream >> 8) as u8, n as u8, (n >> 8) as u8, (n >> 16) as u8];
    f.extend_from_slice(body);
    f
}

/// A data frame carrying JSON as is (Lightspeed), asking for an acknowledgement.
pub fn data_json(stream: u16, seq: u16, json: &str) -> Vec<u8> {
    data(stream, seq, json.as_bytes())
}

/// A data frame carrying any payload (call signalling: Thrift), asking for an acknowledgement.
pub fn data(stream: u16, seq: u16, payload: &[u8]) -> Vec<u8> {
    let mut b = Vec::with_capacity(payload.len() + 2);
    b.push(seq as u8);
    b.push(((seq >> 8) as u8 & 0x7f) | 0x80);
    b.extend_from_slice(payload);
    frame(T_DATA, stream, &b)
}

pub fn ack(stream: u16, seq: u16) -> Vec<u8> {
    frame(T_ACK, stream, &seq.to_le_bytes())
}

/// One record of a WebSocket message.
#[derive(Debug, PartialEq)]
pub struct Frame<'a> {
    pub kind: u8,
    pub stream: u16,
    pub body: &'a [u8],
}

impl Frame<'_> {
    /// For a data frame: its seq, whether an ack is wanted, and the payload after the seq.
    pub fn data(&self) -> Option<(u16, bool, &[u8])> {
        let head = match self.kind {
            T_DATA => 2,
            T_XDATA => 3,
            _ => return None,
        };
        if self.body.len() < head {
            return None;
        }
        Some((u16::from_le_bytes([self.body[0], self.body[1] & 0x7f]), self.body[1] & 0x80 != 0, &self.body[head..]))
    }
}

/// The records of one WebSocket message (a message may hold several).
pub fn frames(buf: &[u8]) -> Vec<Frame<'_>> {
    let mut out = Vec::new();
    let mut at = 0usize;
    while at < buf.len() {
        let kind = buf[at];
        if kind == T_PING || kind == T_PONG || kind == T_DEAUTH {
            out.push(Frame { kind, stream: 0, body: &[] });
            at += 1;
            continue;
        }
        if kind == T_END {
            if buf.len() < at + 3 {
                break;
            }
            out.push(Frame { kind, stream: u16::from_le_bytes([buf[at + 1], buf[at + 2]]), body: &[] });
            at += 3;
            continue;
        }
        if kind == T_DRAIN {
            if buf.len() < at + 4 {
                break;
            }
            let len = buf[at + 1] as usize | (buf[at + 2] as usize) << 8 | (buf[at + 3] as usize) << 16;
            let end = (at + 4 + len).min(buf.len());
            out.push(Frame { kind, stream: 0, body: &buf[at + 4..end] });
            at = end;
            continue;
        }
        if buf.len() < at + 6 {
            break;
        }
        let stream = u16::from_le_bytes([buf[at + 1], buf[at + 2]]);
        let len = buf[at + 3] as usize | (buf[at + 4] as usize) << 8 | (buf[at + 5] as usize) << 16;
        let end = (at + 6 + len).min(buf.len());
        out.push(Frame { kind, stream, body: &buf[at + 6..end] });
        at = end;
    }
    out
}

/// The whole frames at the start of `buf` and how many bytes they take: a stream's bytes come
/// in pieces that need not end on a frame, so the rest waits for the next piece.
pub fn complete_frames(buf: &[u8]) -> (Vec<Frame<'_>>, usize) {
    let mut at = 0usize;
    while at < buf.len() {
        let need = match buf[at] {
            T_PING | T_PONG | T_DEAUTH => 1,
            T_END => 3,
            T_DRAIN => {
                if buf.len() < at + 4 {
                    break;
                }
                4 + (buf[at + 1] as usize | (buf[at + 2] as usize) << 8 | (buf[at + 3] as usize) << 16)
            }
            _ => {
                if buf.len() < at + 6 {
                    break;
                }
                6 + (buf[at + 3] as usize | (buf[at + 4] as usize) << 8 | (buf[at + 5] as usize) << 16)
            }
        };
        if buf.len() < at + need {
            break;
        }
        at += need;
    }
    (frames(&buf[..at]), at)
}

/// Opens a gateway WebSocket with the account's cookies (the upgrade is written by hand so the
/// Cookie and Origin headers are the browser's).
/// The socket, open and upgraded within 30 s in all (TCP, TLS and the HTTP upgrade): a server
/// that takes the connection and then says nothing must not hold its reconnect loop forever.
pub async fn connect(host: &str, path: &str, origin: &str, cookies: &str, ua: &str) -> Result<Ws, String> {
    tokio::time::timeout(std::time::Duration::from_secs(30), open(host, path, origin, cookies, ua))
        .await
        .map_err(|_| "the gateway did not answer in time".to_string())?
}

async fn open(host: &str, path: &str, origin: &str, cookies: &str, ua: &str) -> Result<Ws, String> {
    let b = crate::chrome_net::browser_for(ua);
    crate::chrome_net::websocket(b, &format!("wss://{host}{path}"), origin, Some(cookies)).await.map_err(|e| format!("the gateway refused the connection ({e})"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extended_data_frames_and_split_pieces_are_read() {
        // Type 17: seq 5 wanting an ack, content type 1, payload "hi".
        let x = frame(T_XDATA, 0, &[5, 0x80, 1, b'h', b'i']);
        let fs = frames(&x);
        assert_eq!(fs[0].data(), Some((5, true, &b"hi"[..])));
        // A frame cut in two pieces is read once whole.
        let mut both = vec![T_PING];
        both.extend(&x);
        let (fs, used) = complete_frames(&both[..4]);
        assert_eq!((fs.len(), used), (1, 1));
        let (fs, used) = complete_frames(&both);
        assert_eq!((fs.len(), used), (2, both.len()));
        assert_eq!(fs[1].data(), Some((5, true, &b"hi"[..])));
    }

    #[test]
    fn lightspeed_frames_match_the_browser() {
        // Captured: "0f 00 00 02 00 00 7b 7d" opens stream 0; "0d 00 00 .. .. .. 00 80 {…}".
        assert_eq!(frame(T_OPEN, 0, b"{}"), [0x0f, 0, 0, 2, 0, 0, b'{', b'}']);
        let f = data_json(2, 0, "{\"a\":1}");
        assert_eq!(&f[..8], &[0x0d, 0x02, 0x00, 0x09, 0x00, 0x00, 0x00, 0x80]);
        assert_eq!(ack(1, 0), [0x0c, 1, 0, 2, 0, 0, 0, 0]);
        let mut both = f.clone();
        both.push(T_PING);
        both.extend(ack(3, 5));
        let fs = frames(&both);
        assert_eq!(fs.len(), 3);
        assert_eq!(fs[0].data(), Some((0, true, &b"{\"a\":1}"[..])));
        assert_eq!(fs[1].kind, T_PING);
        assert_eq!((fs[2].kind, fs[2].stream, fs[2].body), (T_ACK, 3, &[5u8, 0][..]));
        // A server push without ack bit, seq 0x0102.
        let push = frame(T_DATA, 4, &[0x02, 0x01, b'{', b'}']);
        assert_eq!(frames(&push)[0].data(), Some((0x0102, false, &b"{}"[..])));
        // Drain (reason 5, connection too old), deauth and end of stream don't put the next
        // record out of step.
        let mut mixed = vec![T_DRAIN, 1, 0, 0, 5, T_DEAUTH, T_END, 7, 0];
        mixed.extend(ack(2, 1));
        let fs = frames(&mixed);
        assert_eq!(fs.len(), 4);
        assert_eq!((fs[0].kind, fs[0].body), (T_DRAIN, &[5u8][..]));
        assert_eq!(fs[1].kind, T_DEAUTH);
        assert_eq!((fs[2].kind, fs[2].stream), (T_END, 7));
        assert_eq!((fs[3].kind, fs[3].stream, fs[3].body), (T_ACK, 2, &[1u8, 0][..]));
    }
}
