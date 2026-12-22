//! MQTToT, the MQTT 3.1 dialect the Instagram app keeps open to `edge-mqtt.facebook.com:443`
//! (TLS) for its realtime: a standard MQTT packet framing whose CONNECT names the protocol
//! "MQTToT" and carries, in place of the usual fields, one zlib-compressed Thrift compact struct
//! (who connects, as which app, its session). Topics are numbers ("146" for the message sync);
//! the payloads published on them are mostly zlib-compressed JSON.
//!
//! Framing and the CONNECT struct adapted from aiograpi's `realtime/mqttot.py` (MIT).

use std::io::Read as _;

use tokio::io::{AsyncRead, AsyncReadExt};

/// The broker the app's realtime connects to.
pub const HOST: &str = "edge-mqtt.facebook.com";
pub const PORT: u16 = 443;

/// The topics, by the numbers the broker uses on the wire.
pub mod topic {
    pub const PUBSUB: &str = "88";
    pub const SEND_MESSAGE: &str = "132";
    pub const SEND_MESSAGE_RESPONSE: &str = "133";
    pub const IRIS_SUB: &str = "134";
    pub const IRIS_SUB_RESPONSE: &str = "135";
    pub const MESSAGE_SYNC: &str = "146";
    pub const REALTIME_SUB: &str = "149";
    pub const REGION_HINT: &str = "150";
    /// The app's foreground state ("/t_fs"): whether the account shows as active now.
    pub const FOREGROUND_STATE: &str = "102";
    /// Call signalling ("/t_rtc_multi", the app's topic map): the multiway messages.
    pub const RTC_MULTI: &str = "98";

    /// A received topic as its number: the broker may name one by its path instead.
    pub fn id(t: &str) -> &str {
        match t {
            "/pubsub" => PUBSUB,
            "/ig_send_message" => SEND_MESSAGE,
            "/ig_send_message_response" => SEND_MESSAGE_RESPONSE,
            "/ig_sub_iris" => IRIS_SUB,
            "/ig_sub_iris_response" => IRIS_SUB_RESPONSE,
            "/ig_message_sync" => MESSAGE_SYNC,
            "/ig_realtime_sub" => REALTIME_SUB,
            "/t_region_hint" => REGION_HINT,
            "/t_rtc_multi" => RTC_MULTI,
            other => other,
        }
    }
}

/// The largest packet taken from the broker (a message sync batch is a few kB; this only
/// stops a broken length from growing the buffer without end).
const MAX_PACKET: usize = 16 << 20;
/// The largest payload inflated (same reason).
const MAX_INFLATED: u64 = 16 << 20;

/// One MQTT packet, as far as this client reads or writes them.
#[derive(Debug, Clone, PartialEq)]
pub enum Packet {
    /// CONNECT (read back only by the tests): the keep-alive and the compressed payload.
    Connect { keep_alive: u16, payload: Vec<u8> },
    /// CONNACK: 0 is accepted. MQTToT may add a payload after the code.
    ConnAck { code: u8 },
    Publish { topic: String, qos: u8, id: Option<u16>, payload: Vec<u8> },
    PubAck(u16),
    SubAck(u16),
    PingReq,
    PingResp,
    Disconnect,
    /// Any other packet type (its 4-bit type).
    Other(u8),
}

fn utf8(s: &str, out: &mut Vec<u8>) {
    out.extend_from_slice(&(s.len() as u16).to_be_bytes());
    out.extend_from_slice(s.as_bytes());
}

/// MQTT's "remaining length": 7 bits a byte, at most 4 bytes (268 435 455).
pub fn remaining_length(mut n: usize, out: &mut Vec<u8>) {
    loop {
        let mut b = (n % 128) as u8;
        n /= 128;
        if n > 0 {
            b |= 0x80;
        }
        out.push(b);
        if n == 0 {
            return;
        }
    }
}

fn packet(first: u8, body: &[u8]) -> Vec<u8> {
    let mut p = Vec::with_capacity(body.len() + 5);
    p.push(first);
    remaining_length(body.len(), &mut p);
    p.extend_from_slice(body);
    p
}

/// CONNECT: protocol "MQTToT" level 3, flags 0xC2 (user name, password, clean session: what
/// the app sets, though both live in the Thrift payload), then the compressed Thrift struct.
pub fn connect(thrift: &[u8], keep_alive: u16) -> Vec<u8> {
    let mut body = Vec::new();
    utf8("MQTToT", &mut body);
    body.extend_from_slice(&[3, 0xC2]);
    body.extend_from_slice(&keep_alive.to_be_bytes());
    body.extend_from_slice(&compress(thrift));
    packet(0x10, &body)
}

/// PUBLISH at QoS 0 or 1 (`id` is the packet id, used at QoS 1 only).
pub fn publish(topic: &str, payload: &[u8], qos: u8, id: u16) -> Vec<u8> {
    let qos = qos.min(1);
    let mut body = Vec::with_capacity(topic.len() + payload.len() + 4);
    utf8(topic, &mut body);
    if qos > 0 {
        body.extend_from_slice(&id.to_be_bytes());
    }
    body.extend_from_slice(payload);
    packet(0x30 | (qos << 1), &body)
}

pub fn puback(id: u16) -> Vec<u8> {
    packet(0x40, &id.to_be_bytes())
}

#[cfg_attr(not(test), allow(dead_code))] // The app's topics come with the CONNECT; kept for tests.
pub fn subscribe(id: u16, topic: &str, qos: u8) -> Vec<u8> {
    let mut body = id.to_be_bytes().to_vec();
    utf8(topic, &mut body);
    body.push(qos);
    packet(0x82, &body)
}

pub const PINGREQ: [u8; 2] = [0xC0, 0x00];
pub const DISCONNECT: [u8; 2] = [0xE0, 0x00];

/// The first whole packet in `buf`, with how many bytes it took; None while incomplete. A
/// length over 4 bytes or past [MAX_PACKET] is an error.
pub fn decode(buf: &[u8]) -> Result<Option<(Packet, usize)>, String> {
    if buf.is_empty() {
        return Ok(None);
    }
    let (mut len, mut mul, mut at) = (0usize, 1usize, 1usize);
    loop {
        let Some(&b) = buf.get(at) else { return Ok(None) };
        at += 1;
        len += (b & 0x7f) as usize * mul;
        if b & 0x80 == 0 {
            break;
        }
        mul *= 128;
        if at > 4 {
            return Err("MQTT: remaining length over 4 bytes".into());
        }
    }
    if len > MAX_PACKET {
        return Err(format!("MQTT: packet of {len} bytes"));
    }
    if buf.len() < at + len {
        return Ok(None);
    }
    let first = buf[0];
    let body = &buf[at..at + len];
    let u16_at = |i: usize| body.get(i..i + 2).map(|b| u16::from_be_bytes([b[0], b[1]]));
    let short = || "MQTT: packet too short".to_string();
    let p = match first >> 4 {
        1 => {
            let n = u16_at(0).ok_or_else(short)? as usize;
            let pos = 2 + n;
            let keep_alive = u16_at(pos + 2).ok_or_else(short)?;
            Packet::Connect { keep_alive, payload: body[pos + 4..].to_vec() }
        }
        2 => Packet::ConnAck { code: *body.get(1).ok_or_else(short)? },
        3 => {
            let n = u16_at(0).ok_or_else(short)? as usize;
            let topic = body.get(2..2 + n).ok_or_else(short)?;
            let topic = String::from_utf8_lossy(topic).into_owned();
            let qos = (first >> 1) & 3;
            let mut pos = 2 + n;
            let id = if qos > 0 {
                let id = u16_at(pos).ok_or_else(short)?;
                pos += 2;
                Some(id)
            } else {
                None
            };
            Packet::Publish { topic, qos, id, payload: body[pos..].to_vec() }
        }
        4 => Packet::PubAck(u16_at(0).ok_or_else(short)?),
        9 => Packet::SubAck(u16_at(0).ok_or_else(short)?),
        12 => Packet::PingReq,
        13 => Packet::PingResp,
        14 => Packet::Disconnect,
        t => Packet::Other(t),
    };
    Ok(Some((p, at + len)))
}

/// Reads packets off a stream. [Self::next] is cancel-safe (bytes read stay in the buffer), so
/// it can sit in a `select!` beside the writes.
pub struct Reader<R> {
    r: R,
    buf: Vec<u8>,
}

impl<R: AsyncRead + Unpin> Reader<R> {
    pub fn new(r: R) -> Self {
        Self { r, buf: Vec::with_capacity(4096) }
    }

    pub async fn next(&mut self) -> Result<Packet, String> {
        loop {
            if let Some((p, n)) = decode(&self.buf)? {
                self.buf.drain(..n);
                return Ok(p);
            }
            match self.r.read_buf(&mut self.buf).await {
                Ok(0) => return Err("the broker closed the connection".into()),
                Ok(_) => {}
                Err(e) => return Err(e.to_string()),
            }
        }
    }
}

/// zlib at level 9, as the app compresses its payloads.
pub fn compress(data: &[u8]) -> Vec<u8> {
    use std::io::Write as _;
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
    let _ = z.write_all(data);
    z.finish().unwrap_or_default()
}

/// A payload inflated when it is zlib (its two header bytes), else as it came. None when it
/// can't be inflated whole: broken, or larger than [MAX_INFLATED] (never a part of it).
pub fn inflate(data: &[u8]) -> Option<Vec<u8>> {
    let zlib = data.len() >= 2 && data[0] == 0x78 && u16::from_be_bytes([data[0], data[1]]) % 31 == 0;
    if !zlib {
        return Some(data.to_vec());
    }
    let mut out = Vec::new();
    flate2::read::ZlibDecoder::new(data).take(MAX_INFLATED + 1).read_to_end(&mut out).ok()?;
    (out.len() as u64 <= MAX_INFLATED).then_some(out)
}

// ---- Thrift compact, the shapes MQTToT uses ----

const T_TRUE: u8 = 1;
const T_FALSE: u8 = 2;
const T_BYTE: u8 = 3;
const T_I16: u8 = 4;
const T_I32: u8 = 5;
const T_I64: u8 = 6;
const T_DOUBLE: u8 = 7;
const T_BINARY: u8 = 8;
const T_LIST: u8 = 9;
const T_SET: u8 = 10;
const T_MAP: u8 = 11;
const T_STRUCT: u8 = 12;

fn varint(mut v: u64, out: &mut Vec<u8>) {
    loop {
        if v < 0x80 {
            out.push(v as u8);
            return;
        }
        out.push((v as u8 & 0x7f) | 0x80);
        v >>= 7;
    }
}

fn zigzag(v: i64) -> u64 {
    ((v << 1) ^ (v >> 63)) as u64
}

fn unzigzag(v: u64) -> i64 {
    ((v >> 1) as i64) ^ -((v & 1) as i64)
}

/// A Thrift compact struct writer: fields are written in the order they are called, each
/// header as the delta from the previous field id (or the long form).
#[derive(Default)]
pub struct ThriftWriter {
    buf: Vec<u8>,
    last: i16,
    stack: Vec<i16>,
}

impl ThriftWriter {
    fn field(&mut self, id: i16, ty: u8) {
        let delta = id - self.last;
        if (1..=15).contains(&delta) {
            self.buf.push(((delta as u8) << 4) | ty);
        } else {
            self.buf.push(ty);
            varint(zigzag(id as i64), &mut self.buf);
        }
        self.last = id;
    }

    pub fn bool(&mut self, id: i16, v: bool) -> &mut Self {
        self.field(id, if v { T_TRUE } else { T_FALSE });
        self
    }

    pub fn byte(&mut self, id: i16, v: i8) -> &mut Self {
        self.field(id, T_BYTE);
        self.buf.push(v as u8);
        self
    }

    pub fn i32(&mut self, id: i16, v: i32) -> &mut Self {
        self.field(id, T_I32);
        varint(zigzag(v as i64), &mut self.buf);
        self
    }

    pub fn i64(&mut self, id: i16, v: i64) -> &mut Self {
        self.field(id, T_I64);
        varint(zigzag(v), &mut self.buf);
        self
    }

    pub fn binary(&mut self, id: i16, v: &[u8]) -> &mut Self {
        self.field(id, T_BINARY);
        varint(v.len() as u64, &mut self.buf);
        self.buf.extend_from_slice(v);
        self
    }

    pub fn string(&mut self, id: i16, v: &str) -> &mut Self {
        self.binary(id, v.as_bytes())
    }

    pub fn list_i32(&mut self, id: i16, v: &[i32]) -> &mut Self {
        self.field(id, T_LIST);
        if v.len() < 15 {
            self.buf.push(((v.len() as u8) << 4) | T_I32);
        } else {
            self.buf.push(0xF0 | T_I32);
            varint(v.len() as u64, &mut self.buf);
        }
        for x in v {
            varint(zigzag(*x as i64), &mut self.buf);
        }
        self
    }

    /// A map of strings to strings.
    pub fn map_str(&mut self, id: i16, v: &[(&str, &str)]) -> &mut Self {
        self.field(id, T_MAP);
        varint(v.len() as u64, &mut self.buf);
        if !v.is_empty() {
            self.buf.push((T_BINARY << 4) | T_BINARY);
            for (k, x) in v {
                varint(k.len() as u64, &mut self.buf);
                self.buf.extend_from_slice(k.as_bytes());
                varint(x.len() as u64, &mut self.buf);
                self.buf.extend_from_slice(x.as_bytes());
            }
        }
        self
    }

    pub fn begin(&mut self, id: i16) -> &mut Self {
        self.field(id, T_STRUCT);
        self.stack.push(self.last);
        self.last = 0;
        self
    }

    pub fn end(&mut self) -> &mut Self {
        self.buf.push(0);
        self.last = self.stack.pop().unwrap_or(0);
        self
    }

    /// The struct, closed with its stop byte.
    pub fn finish(mut self) -> Vec<u8> {
        self.buf.push(0);
        self.buf
    }
}

/// A Thrift compact value, as read back.
#[derive(Debug, Clone, PartialEq)]
pub enum TValue {
    Bool(bool),
    Int(i64),
    Double(f64),
    Binary(Vec<u8>),
    List(Vec<TValue>),
    Map(Vec<(TValue, TValue)>),
    Struct(Vec<(i16, TValue)>),
}

impl TValue {
    pub fn str(&self) -> Option<&str> {
        match self {
            TValue::Binary(b) => std::str::from_utf8(b).ok(),
            _ => None,
        }
    }
}

struct TReader<'a> {
    b: &'a [u8],
    at: usize,
}

impl TReader<'_> {
    fn byte(&mut self) -> Option<u8> {
        let c = *self.b.get(self.at)?;
        self.at += 1;
        Some(c)
    }

    fn varint(&mut self) -> Option<u64> {
        let mut v = 0u64;
        for shift in (0..64).step_by(7) {
            let c = self.byte()?;
            v |= u64::from(c & 0x7f) << shift;
            if c & 0x80 == 0 {
                return Some(v);
            }
        }
        None
    }

    fn value(&mut self, ty: u8, depth: u8) -> Option<TValue> {
        if depth > 16 {
            return None;
        }
        Some(match ty {
            T_TRUE => TValue::Bool(true),
            T_FALSE => TValue::Bool(false),
            T_BYTE => TValue::Int(self.byte()? as i8 as i64),
            T_I16 | T_I32 | T_I64 => TValue::Int(unzigzag(self.varint()?)),
            T_DOUBLE => {
                let b = self.b.get(self.at..self.at + 8)?;
                self.at += 8;
                TValue::Double(f64::from_le_bytes(b.try_into().ok()?))
            }
            T_BINARY => {
                let n = self.varint()? as usize;
                let b = self.b.get(self.at..self.at.checked_add(n)?)?.to_vec();
                self.at += n;
                TValue::Binary(b)
            }
            T_LIST | T_SET => {
                let h = self.byte()?;
                let n = if h >> 4 == 15 { self.varint()? as usize } else { (h >> 4) as usize };
                let et = h & 0x0f;
                let mut v = Vec::with_capacity(n.min(1024));
                for _ in 0..n {
                    // In a list, booleans are one byte each (1 true).
                    v.push(if et == T_TRUE || et == T_FALSE { TValue::Bool(self.byte()? == 1) } else { self.value(et, depth + 1)? });
                }
                TValue::List(v)
            }
            T_MAP => {
                let n = self.varint()? as usize;
                let mut v = Vec::with_capacity(n.min(1024));
                if n > 0 {
                    let kv = self.byte()?;
                    for _ in 0..n {
                        let k = self.value(kv >> 4, depth + 1)?;
                        let x = self.value(kv & 0x0f, depth + 1)?;
                        v.push((k, x));
                    }
                }
                TValue::Map(v)
            }
            T_STRUCT => TValue::Struct(self.fields(depth + 1)?),
            _ => return None,
        })
    }

    fn fields(&mut self, depth: u8) -> Option<Vec<(i16, TValue)>> {
        let mut out = Vec::new();
        let mut last: i16 = 0;
        loop {
            let h = self.byte()?;
            if h == 0 {
                return Some(out);
            }
            let ty = h & 0x0f;
            let id = match h >> 4 {
                0 => unzigzag(self.varint()?) as i16,
                d => last.checked_add(d as i16)?,
            };
            last = id;
            out.push((id, self.value(ty, depth)?));
        }
    }
}

/// A Thrift compact struct's fields, in order. None when it doesn't read as one (or is cut
/// short: a struct missing its stop byte is taken as ended there).
pub fn read_struct(b: &[u8]) -> Option<Vec<(i16, TValue)>> {
    let mut r = TReader { b, at: 0 };
    let mut out = Vec::new();
    let mut last: i16 = 0;
    while r.at < b.len() {
        let h = r.byte()?;
        if h == 0 {
            break;
        }
        let ty = h & 0x0f;
        let id = match h >> 4 {
            0 => unzigzag(r.varint()?) as i16,
            d => last.checked_add(d as i16)?,
        };
        last = id;
        out.push((id, r.value(ty, 0)?));
    }
    Some(out)
}

/// A field of a struct read by [read_struct].
pub fn field(fields: &[(i16, TValue)], id: i16) -> Option<&TValue> {
    fields.iter().find(|(i, _)| *i == id).map(|(_, v)| v)
}

/// The CONNECT payload's fields (`clientInfo` is struct field 4).
#[derive(Clone, Debug)]
pub struct ConnectInfo {
    pub client_identifier: String,
    pub user_id: i64,
    pub user_agent: String,
    pub client_capabilities: i64,
    pub endpoint_capabilities: i64,
    pub publish_format: i32,
    pub no_automatic_foreground: bool,
    pub make_user_available_in_foreground: bool,
    pub device_id: String,
    pub is_initially_foreground: bool,
    pub network_type: i32,
    pub network_subtype: i32,
    pub client_mqtt_session_id: i64,
    pub subscribe_topics: Vec<i32>,
    pub client_type: String,
    pub app_id: i64,
    pub device_secret: String,
    pub client_stack: i8,
    pub password: String,
    pub app_specific_info: Vec<(String, String)>,
}

impl ConnectInfo {
    /// The Thrift struct, its fields in the order the app writes them.
    pub fn to_thrift(&self) -> Vec<u8> {
        let mut w = ThriftWriter::default();
        w.string(1, &self.client_identifier);
        w.begin(4)
            .i64(1, self.user_id)
            .string(2, &self.user_agent)
            .i64(3, self.client_capabilities)
            .i64(4, self.endpoint_capabilities)
            .i32(5, self.publish_format)
            .bool(6, self.no_automatic_foreground)
            .bool(7, self.make_user_available_in_foreground)
            .string(8, &self.device_id)
            .bool(9, self.is_initially_foreground)
            .i32(10, self.network_type)
            .i32(11, self.network_subtype)
            .i64(12, self.client_mqtt_session_id)
            .list_i32(14, &self.subscribe_topics)
            .string(15, &self.client_type)
            .i64(16, self.app_id)
            .string(20, &self.device_secret)
            .byte(21, self.client_stack)
            .end();
        w.string(5, &self.password);
        if !self.app_specific_info.is_empty() {
            let kv: Vec<(&str, &str)> = self.app_specific_info.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
            w.map_str(10, &kv);
        }
        w.finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
    }

    /// The fixture's connection, as aiograpi's `MQTToTConnection.to_thrift` encodes it.
    fn fixture_info() -> ConnectInfo {
        ConnectInfo {
            client_identifier: "0123456789abcdef0123".into(),
            user_id: 1111,
            user_agent: "Instagram 458.0.0.58.163 Android (34/14; 480dpi; 1080x2340; samsung; SM-S921B; e1s; s5e9945; en_US; 1133011060)".into(),
            client_capabilities: 183,
            endpoint_capabilities: 0,
            publish_format: 1,
            no_automatic_foreground: false,
            make_user_available_in_foreground: true,
            device_id: "0123456789abcdef0123456789abcdef".into(),
            is_initially_foreground: true,
            network_type: 1,
            network_subtype: 0,
            client_mqtt_session_id: 1_765_600_000,
            subscribe_topics: vec![88, 135, 149, 150, 133, 146],
            client_type: "cookie_auth".into(),
            app_id: 567_067_343_352_427,
            device_secret: String::new(),
            client_stack: 3,
            password: "sessionid=1111%3Aabc%3A1".into(),
            app_specific_info: vec![
                ("app_version".into(), "458.0.0.58.163".into()),
                ("X-IG-Capabilities".into(), "3brTv10C".into()),
                ("platform".into(), "android".into()),
            ],
        }
    }

    /// Generated by aiograpi's mqttot.py (`MQTToTConnection(...).to_thrift().hex()`) from the
    /// same values as [fixture_info].
    const CONNECT_FIXTURE: &str = "181430313233343536373839616263646566303132333c16ae11186f496e7374616772616d203435382e302e302e35382e31363320416e64726f6964202833342f31343b203438306470693b203130383078323334303b2073616d73756e673b20534d2d53393231423b206531733b20733565393934353b20656e5f55533b20313133333031313036302916ee021600150212111820303132333435363738396162636465663031323334353637383961626364656611150215001680ace7930d2965b0018e02aa02ac028a02a402180b636f6f6b69655f6175746816d6c983f9d4ef81024800130300181873657373696f6e69643d31313131253341616263253341315b03880b6170705f76657273696f6e0e3435382e302e302e35382e31363311582d49472d4361706162696c697469657308336272547631304308706c6174666f726d07616e64726f696400";

    #[test]
    fn connect_payload_matches_the_reference_encoder() {
        assert_eq!(fixture_info().to_thrift(), hex(CONNECT_FIXTURE));
    }

    #[test]
    fn connect_packet_round_trips() {
        let info = fixture_info();
        let p = connect(&info.to_thrift(), 60);
        assert_eq!(&p[..1], &[0x10]);
        let (pkt, n) = decode(&p).unwrap().unwrap();
        assert_eq!(n, p.len());
        let Packet::Connect { keep_alive, payload } = pkt else { panic!("{pkt:?}") };
        assert_eq!(keep_alive, 60);
        // The protocol name and level as the app sends them.
        assert_eq!(&p[p.len() - payload.len() - 12..p.len() - payload.len()], &[0, 6, b'M', b'Q', b'T', b'T', b'o', b'T', 3, 0xC2, 0, 60]);
        let thrift = inflate(&payload).unwrap();
        assert_eq!(thrift, info.to_thrift());
        let f = read_struct(&thrift).unwrap();
        assert_eq!(field(&f, 1).and_then(TValue::str), Some("0123456789abcdef0123"));
        assert_eq!(field(&f, 5).and_then(TValue::str), Some("sessionid=1111%3Aabc%3A1"));
        let Some(TValue::Struct(ci)) = field(&f, 4) else { panic!("no clientInfo") };
        assert_eq!(field(ci, 1), Some(&TValue::Int(1111)));
        assert_eq!(field(ci, 7), Some(&TValue::Bool(true)));
        assert_eq!(field(ci, 6), Some(&TValue::Bool(false)));
        assert_eq!(field(ci, 15).and_then(TValue::str), Some("cookie_auth"));
        assert_eq!(field(ci, 16), Some(&TValue::Int(567_067_343_352_427)));
        assert_eq!(field(ci, 21), Some(&TValue::Int(3)));
        assert_eq!(field(ci, 14), Some(&TValue::List([88, 135, 149, 150, 133, 146].iter().map(|x| TValue::Int(*x)).collect())));
        let Some(TValue::Map(m)) = field(&f, 10) else { panic!("no appSpecificInfo") };
        assert_eq!(m.len(), 3);
        assert_eq!(m[2], (TValue::Binary(b"platform".to_vec()), TValue::Binary(b"android".to_vec())));
    }

    #[test]
    fn packets_match_the_reference_encoder() {
        // aiograpi: write_publish_packet("134", b"xyz", qos=1, packet_id=300), write_subscribe_packet("/x", packet_id=2).
        assert_eq!(publish("134", b"xyz", 1, 300), hex("320a0003313334012c78797a"));
        assert_eq!(subscribe(2, "/x", 1), hex("8207000200022f7801"));
        assert_eq!(puback(0x1234), vec![0x40, 0x02, 0x12, 0x34]);
        assert_eq!(decode(&PINGREQ).unwrap(), Some((Packet::PingReq, 2)));
        assert_eq!(decode(&[0xD0, 0x00]).unwrap(), Some((Packet::PingResp, 2)));
        assert_eq!(decode(&DISCONNECT).unwrap(), Some((Packet::Disconnect, 2)));
        assert_eq!(decode(&[0x20, 0x02, 0x00, 0x05]).unwrap(), Some((Packet::ConnAck { code: 5 }, 4)));
        // MQTToT's CONNACK may carry a payload after the code.
        assert_eq!(decode(&[0x20, 0x04, 0x00, 0x00, 0xAB, 0xCD]).unwrap(), Some((Packet::ConnAck { code: 0 }, 6)));
        assert_eq!(decode(&[0x90, 0x03, 0x00, 0x07, 0x01]).unwrap(), Some((Packet::SubAck(7), 5)));
    }

    #[test]
    fn remaining_lengths_at_their_edges() {
        // aiograpi's _encode_remaining_length: 127, 128, 16383, 16384, 268435455.
        for (n, want) in [(0, "00"), (127, "7f"), (128, "8001"), (16_383, "ff7f"), (16_384, "808001"), (2_097_151, "ffff7f"), (2_097_152, "80808001"), (268_435_455, "ffffff7f")] {
            let mut out = Vec::new();
            remaining_length(n, &mut out);
            assert_eq!(out, hex(want), "{n}");
        }
        // Publishes whose length crosses each edge round-trip, and decode waits for the rest.
        for size in [0usize, 120, 121, 122, 16_370, 16_380, 16_400, 70_000] {
            let payload = vec![0x5a; size];
            let p = publish("146", &payload, 1, 9);
            for cut in [1, 2, p.len() / 2, p.len() - 1] {
                assert_eq!(decode(&p[..cut]).unwrap(), None, "size {size}, cut {cut}");
            }
            let mut two = p.clone();
            two.extend_from_slice(&PINGREQ);
            let (pkt, n) = decode(&two).unwrap().unwrap();
            assert_eq!(n, p.len());
            assert_eq!(pkt, Packet::Publish { topic: "146".into(), qos: 1, id: Some(9), payload });
        }
        let p = publish("88", b"q0", 0, 0);
        assert_eq!(decode(&p).unwrap().unwrap().0, Packet::Publish { topic: "88".into(), qos: 0, id: None, payload: b"q0".to_vec() });
        // Five length bytes, or a length past the cap: refused, not waited for.
        assert!(decode(&[0x30, 0x80, 0x80, 0x80, 0x80, 0x01]).is_err());
        assert!(decode(&[0x30, 0xff, 0xff, 0xff, 0x7f]).is_err());
    }

    #[tokio::test]
    async fn the_reader_takes_packets_split_anywhere() {
        let mut bytes = publish("146", &compress(br#"[{"a":1}]"#), 1, 5);
        bytes.extend_from_slice(&[0xD0, 0x00]);
        let (mut a, b) = tokio::io::duplex(8);
        let w = tokio::spawn(async move {
            use tokio::io::AsyncWriteExt as _;
            for c in bytes.chunks(3) {
                a.write_all(c).await.unwrap();
            }
        });
        let mut r = Reader::new(b);
        let Packet::Publish { topic, id, payload, .. } = r.next().await.unwrap() else { panic!() };
        assert_eq!((topic.as_str(), id), ("146", Some(5)));
        assert_eq!(inflate(&payload).unwrap(), br#"[{"a":1}]"#);
        assert_eq!(inflate(&payload[..payload.len() - 6]), None, "cut short");
        assert_eq!(inflate(&compress(&vec![0; MAX_INFLATED as usize + 1])), None, "too large");
        assert_eq!(r.next().await.unwrap(), Packet::PingResp);
        w.await.unwrap();
        assert!(r.next().await.is_err(), "end of stream");
    }

    #[test]
    fn thrift_reads_long_field_ids_and_skips_nothing() {
        let mut w = ThriftWriter::default();
        w.string(1, "direct").string(2, "{}").i64(40, -3).bool(41, true);
        let f = read_struct(&w.finish()).unwrap();
        assert_eq!(field(&f, 1).and_then(TValue::str), Some("direct"));
        assert_eq!(field(&f, 40), Some(&TValue::Int(-3)));
        assert_eq!(field(&f, 41), Some(&TValue::Bool(true)));
        assert!(read_struct(&[0x18, 0x05, b'a']).is_none(), "a string cut short");
        assert_eq!(inflate(b"plain").unwrap(), b"plain");
        assert_eq!(topic::id("/ig_message_sync"), topic::MESSAGE_SYNC);
        assert_eq!(topic::id("146"), "146");
        assert_eq!(topic::id("/t_rtc_multi"), topic::RTC_MULTI);
        assert_eq!(topic::id("/pubsub"), topic::PUBSUB);
    }
}
