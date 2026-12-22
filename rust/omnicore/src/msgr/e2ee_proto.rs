// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.
//
// Messenger's encrypted message layers, ported from whatsmeow (Copyright (c) 2024 Tulir Asokan,
// MPL-2.0): proto/waMsgTransport, proto/waMsgApplication, proto/waConsumerApplication,
// proto/waCommon, proto/waMediaTransport (field numbers) and sendfb.go / armadillomessage.go
// (how the layers nest, the versions and the stanza attributes). Hand-written encoders and
// decoders over `pb.rs` instead of generated code; only the fields Mosaik uses are kept.

use super::pb::{PbError, W, each};

/// `<enc v=…>` of a Messenger message.
pub const FB_MESSAGE_VERSION: u32 = 3;
/// `MessageTransport.payload.applicationPayload.version` for Messenger (Instagram uses 3).
pub const FB_MESSAGE_APPLICATION_VERSION: i32 = 2;
pub const IG_MESSAGE_APPLICATION_VERSION: i32 = 3;
pub const FB_CONSUMER_MESSAGE_VERSION: i32 = 1;
pub const FB_ARMADILLO_MESSAGE_VERSION: i32 = 1;

type Res<T> = Result<T, PbError>;

/// WACommon.SubProtocol: a versioned, still-encoded inner message.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SubProtocol {
    pub payload: Vec<u8>,
    pub version: i32,
}

impl SubProtocol {
    fn encode(&self, w: &mut W) {
        w.bytes(1, &self.payload);
        w.int(2, self.version as i64);
    }
    fn decode(buf: &[u8]) -> Res<Self> {
        let mut s = SubProtocol::default();
        each(buf, |n, v| {
            match n {
                1 => s.payload = v.bytes().to_vec(),
                2 => s.version = v.u64() as i32,
                _ => {}
            }
            Ok(())
        })?;
        Ok(s)
    }
}

// ---- WAMsgTransport.MessageTransport ----

#[derive(Debug, Clone, Default, PartialEq)]
pub struct DeviceSentMessage {
    pub destination_jid: String,
    pub phash: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct SenderKeyDistribution {
    pub group_id: String,
    /// The Signal SenderKeyDistributionMessage, serialized.
    pub axolotl: Vec<u8>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct BackupDirective {
    pub message_id: String,
    /// NOOP 0, UPSERT 1, DELETE 2, UPSERT_AND_DELETE 3.
    pub action: u32,
}

/// The plaintext of every Messenger `<enc v="3">`, flattened: `payload` and `protocol`
/// (integral + ancillary) as in the proto.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MessageTransport {
    /// payload.applicationPayload: an encoded MessageApplication (version 2) or IG transport (3).
    pub application: Option<SubProtocol>,
    pub padding: Option<Vec<u8>>,
    pub dsm: Option<DeviceSentMessage>,
    pub skdm: Option<SenderKeyDistribution>,
    pub backup_directive: Option<BackupDirective>,
}

impl MessageTransport {
    pub fn encode(&self) -> Vec<u8> {
        let mut w = W::new();
        if let Some(app) = &self.application {
            w.msg(1, |p| {
                p.msg(1, |s| app.encode(s));
                p.uint(3, 0); // futureProof = PLACEHOLDER
            });
        }
        w.msg(2, |proto| {
            proto.msg(1, |integral| {
                if let Some(pad) = &self.padding {
                    integral.bytes(1, pad);
                }
                if let Some(dsm) = &self.dsm {
                    integral.msg(2, |d| {
                        d.string(1, &dsm.destination_jid);
                        d.string(2, &dsm.phash);
                    });
                }
            });
            if self.skdm.is_some() || self.backup_directive.is_some() {
                proto.msg(2, |anc| {
                    if let Some(s) = &self.skdm {
                        anc.msg(2, |m| {
                            m.string(1, &s.group_id);
                            m.bytes(2, &s.axolotl);
                        });
                    }
                    if let Some(b) = &self.backup_directive {
                        anc.msg(5, |m| {
                            m.string(1, &b.message_id);
                            m.uint(2, b.action as u64);
                        });
                    }
                });
            }
        });
        w.finish()
    }

    pub fn decode(buf: &[u8]) -> Res<Self> {
        let mut t = MessageTransport::default();
        each(buf, |n, v| {
            match n {
                1 => each(v.bytes(), |n, v| {
                    if n == 1 {
                        t.application = Some(SubProtocol::decode(v.bytes())?);
                    }
                    Ok(())
                })?,
                2 => each(v.bytes(), |n, v| {
                    match n {
                        1 => each(v.bytes(), |n, v| {
                            match n {
                                1 => t.padding = Some(v.bytes().to_vec()),
                                2 => {
                                    let mut d = DeviceSentMessage::default();
                                    each(v.bytes(), |n, v| {
                                        match n {
                                            1 => d.destination_jid = v.string(),
                                            2 => d.phash = v.string(),
                                            _ => {}
                                        }
                                        Ok(())
                                    })?;
                                    t.dsm = Some(d);
                                }
                                _ => {}
                            }
                            Ok(())
                        })?,
                        2 => each(v.bytes(), |n, v| {
                            match n {
                                2 => {
                                    let mut s = SenderKeyDistribution::default();
                                    each(v.bytes(), |n, v| {
                                        match n {
                                            1 => s.group_id = v.string(),
                                            2 => s.axolotl = v.bytes().to_vec(),
                                            _ => {}
                                        }
                                        Ok(())
                                    })?;
                                    t.skdm = Some(s);
                                }
                                5 => {
                                    let mut b = BackupDirective::default();
                                    each(v.bytes(), |n, v| {
                                        match n {
                                            1 => b.message_id = v.string(),
                                            2 => b.action = v.u64() as u32,
                                            _ => {}
                                        }
                                        Ok(())
                                    })?;
                                    t.backup_directive = Some(b);
                                }
                                _ => {}
                            }
                            Ok(())
                        })?,
                        _ => {}
                    }
                    Ok(())
                })?,
                _ => {}
            }
            Ok(())
        })?;
        Ok(t)
    }
}

/// Random padding as whatsmeow's `padMessage(nil)`: 1..=15 bytes, each equal to the count.
pub fn random_padding() -> Vec<u8> {
    let mut b = [0u8; 1];
    let _ = getrandom::getrandom(&mut b);
    let n = match b[0] & 0x0f {
        0 => 0x0f,
        n => n,
    };
    vec![n; n as usize]
}

// ---- WAMsgApplication.MessageApplication ----

#[derive(Debug, Clone, PartialEq, Default)]
pub enum AppContent {
    #[default]
    None,
    /// subProtocol.consumerMessage: an encoded ConsumerApplication.
    Consumer(SubProtocol),
    /// subProtocol.armadillo: an encoded Armadillo message (Messenger-specific extras).
    Armadillo(SubProtocol),
    /// Another payload kind (core content, signal, business, payment, multi-device, voip):
    /// the protobuf field number, for logs.
    Other(&'static str, u32),
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Quoted {
    pub stanza_id: String,
    pub remote_jid: String,
    pub participant: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct AppMetadata {
    pub quoted: Option<Quoted>,
    pub franking_key: Option<Vec<u8>>,
    pub franking_version: Option<i32>,
    pub is_forwarded: bool,
    pub thread_type: u32,
    pub group_id: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct MessageApplication {
    pub content: AppContent,
    pub metadata: AppMetadata,
}

impl MessageApplication {
    pub fn encode(&self) -> Vec<u8> {
        let mut w = W::new();
        let sub = match &self.content {
            AppContent::Consumer(s) => Some((2, s)),
            AppContent::Armadillo(s) => Some((7, s)),
            _ => None,
        };
        if let Some((field, s)) = sub {
            w.msg(1, |p| {
                p.msg(4, |sp| {
                    sp.uint(1, 0); // futureProof = PLACEHOLDER
                    sp.msg(field, |m| s.encode(m));
                })
            });
        }
        let m = &self.metadata;
        w.msg(2, |md| {
            if m.is_forwarded {
                md.boolean(6, true);
            }
            if let Some(k) = &m.franking_key {
                md.bytes(8, k);
            }
            if let Some(v) = m.franking_version {
                md.int(9, v as i64);
            }
            if let Some(q) = &m.quoted {
                md.msg(10, |qm| {
                    qm.string(1, &q.stanza_id);
                    if !q.remote_jid.is_empty() {
                        qm.string(2, &q.remote_jid);
                    }
                    if !q.participant.is_empty() {
                        qm.string(3, &q.participant);
                    }
                });
            }
            if m.thread_type != 0 {
                md.uint(11, m.thread_type as u64);
            }
            md.opt_str(13, &m.group_id);
        });
        w.finish()
    }

    pub fn decode(buf: &[u8]) -> Res<Self> {
        let mut a = MessageApplication::default();
        each(buf, |n, v| {
            match n {
                1 => each(v.bytes(), |n, v| {
                    a.content = match n {
                        1 => AppContent::Other("core content", 1),
                        2 => AppContent::Other("signal", 2),
                        3 => AppContent::Other("application data", 3),
                        4 => {
                            let mut c = AppContent::None;
                            each(v.bytes(), |n, v| {
                                c = match n {
                                    2 => AppContent::Consumer(SubProtocol::decode(v.bytes())?),
                                    7 => AppContent::Armadillo(SubProtocol::decode(v.bytes())?),
                                    3 => AppContent::Other("business", 3),
                                    4 => AppContent::Other("payment", 4),
                                    5 => AppContent::Other("multi-device", 5),
                                    6 => AppContent::Other("voip", 6),
                                    _ => return Ok(()),
                                };
                                Ok(())
                            })?;
                            c
                        }
                        _ => return Ok(()),
                    };
                    Ok(())
                })?,
                2 => each(v.bytes(), |n, v| {
                    let m = &mut a.metadata;
                    match n {
                        6 => m.is_forwarded = v.u64() != 0,
                        8 => m.franking_key = Some(v.bytes().to_vec()),
                        9 => m.franking_version = Some(v.u64() as i32),
                        10 => {
                            let mut q = Quoted::default();
                            each(v.bytes(), |n, v| {
                                match n {
                                    1 => q.stanza_id = v.string(),
                                    2 => q.remote_jid = v.string(),
                                    3 => q.participant = v.string(),
                                    _ => {}
                                }
                                Ok(())
                            })?;
                            m.quoted = Some(q);
                        }
                        11 => m.thread_type = v.u64() as u32,
                        13 => m.group_id = Some(v.string()),
                        _ => {}
                    }
                    Ok(())
                })?,
                _ => {}
            }
            Ok(())
        })?;
        Ok(a)
    }
}

// ---- WAConsumerApplication.ConsumerApplication ----

/// WACommon.MessageKey.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MessageKey {
    pub remote_jid: String,
    pub from_me: bool,
    pub id: String,
    pub participant: String,
}

impl MessageKey {
    fn encode(&self, w: &mut W) {
        w.string(1, &self.remote_jid);
        w.boolean(2, self.from_me);
        w.string(3, &self.id);
        if !self.participant.is_empty() {
            w.string(4, &self.participant);
        }
    }
    fn decode(buf: &[u8]) -> Res<Self> {
        let mut k = MessageKey::default();
        each(buf, |n, v| {
            match n {
                1 => k.remote_jid = v.string(),
                2 => k.from_me = v.u64() != 0,
                3 => k.id = v.string(),
                4 => k.participant = v.string(),
                _ => {}
            }
            Ok(())
        })?;
        Ok(k)
    }
}

/// WACommon.MessageText (text + mentioned JIDs).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MessageText {
    pub text: String,
    pub mentioned_jids: Vec<String>,
}

impl MessageText {
    pub fn plain(text: &str) -> Self {
        MessageText { text: text.to_string(), mentioned_jids: vec![] }
    }
    fn encode(&self, w: &mut W) {
        w.string(1, &self.text);
        for j in &self.mentioned_jids {
            w.string(2, j);
        }
    }
    fn decode(buf: &[u8]) -> Res<Self> {
        let mut t = MessageText::default();
        each(buf, |n, v| {
            match n {
                1 => t.text = v.string(),
                2 => t.mentioned_jids.push(v.string()),
                _ => {}
            }
            Ok(())
        })?;
        Ok(t)
    }
}

/// Download data of an attachment (WAMediaTransport inside the per-kind transport).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Media {
    pub file_sha256: Vec<u8>,
    pub media_key: Vec<u8>,
    pub file_enc_sha256: Vec<u8>,
    pub direct_path: String,
    pub media_key_timestamp: i64,
    pub file_length: u64,
    pub mimetype: String,
    pub object_id: String,
    pub width: u32,
    pub height: u32,
    /// Length of a voice message or video, in seconds (sent; read back for videos only).
    pub seconds: u32,
}

impl Media {
    /// Decodes an `<Kind>Transport` (image, video, audio, document, sticker all keep
    /// `integral.transport` = WAMediaTransport at field 1.1; image and video keep
    /// `ancillary.height/width` at 2.1 / 2.2).
    /// The `<Kind>Transport` of an attachment being sent (the mirror of `from_transport`).
    pub fn transport(&self, kind: MediaKind) -> Vec<u8> {
        let mut w = W::new();
        w.msg(1, |i| {
            i.msg(1, |t| {
                t.msg(1, |g| {
                    g.bytes(1, &self.file_sha256);
                    g.bytes(2, &self.media_key);
                    g.bytes(3, &self.file_enc_sha256);
                    g.string(4, &self.direct_path);
                    g.int(5, self.media_key_timestamp);
                });
                t.msg(2, |a| {
                    a.uint(1, self.file_length);
                    a.string(2, &self.mimetype);
                    if !self.object_id.is_empty() {
                        a.string(4, &self.object_id);
                    }
                });
            });
        });
        match kind {
            MediaKind::Image if self.width > 0 => w.msg(2, |a| {
                a.uint(1, self.height as u64);
                a.uint(2, self.width as u64);
            }),
            MediaKind::Video => w.msg(2, |a| {
                a.uint(1, self.seconds as u64);
                if self.width > 0 {
                    a.uint(4, self.height as u64);
                    a.uint(5, self.width as u64);
                }
            }),
            MediaKind::Audio | MediaKind::Voice => w.msg(2, |a| a.uint(1, self.seconds as u64)),
            MediaKind::Sticker if self.width > 0 => w.msg(2, |a| {
                a.uint(2, self.height as u64);
                a.uint(3, self.width as u64);
            }),
            _ => {}
        }
        w.finish()
    }

    fn from_transport(sub: &SubProtocol) -> Res<Self> {
        let mut m = Media::default();
        each(&sub.payload, |n, v| {
            match n {
                1 => each(v.bytes(), |n, v| {
                    if n == 1 {
                        each(v.bytes(), |n, v| {
                            match n {
                                1 => each(v.bytes(), |n, v| {
                                    match n {
                                        1 => m.file_sha256 = v.bytes().to_vec(),
                                        2 => m.media_key = v.bytes().to_vec(),
                                        3 => m.file_enc_sha256 = v.bytes().to_vec(),
                                        4 => m.direct_path = v.string(),
                                        5 => m.media_key_timestamp = v.u64() as i64,
                                        _ => {}
                                    }
                                    Ok(())
                                })?,
                                2 => each(v.bytes(), |n, v| {
                                    match n {
                                        1 => m.file_length = v.u64(),
                                        2 => m.mimetype = v.string(),
                                        4 => m.object_id = v.string(),
                                        _ => {}
                                    }
                                    Ok(())
                                })?,
                                _ => {}
                            }
                            Ok(())
                        })?;
                    }
                    Ok(())
                })?,
                2 => {
                    // Only image/video ancillaries put dimensions here; other kinds use other
                    // fields at these numbers, which are not varints and are ignored.
                    let _ = each(v.bytes(), |n, v| {
                        if let super::pb::V::Varint(x) = v {
                            match n {
                                1 => m.height = x as u32,
                                2 => m.width = x as u32,
                                _ => {}
                            }
                        }
                        Ok(())
                    });
                }
                _ => {}
            }
            Ok(())
        })?;
        Ok(m)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaKind {
    Image,
    Video,
    Audio,
    Voice,
    Document,
    Sticker,
}

impl MediaKind {
    /// The `mediatype` stanza attribute (sendfb.go getAttrsFromFBConsumerMessage).
    pub fn stanza_type(self) -> &'static str {
        match self {
            MediaKind::Image => "image",
            MediaKind::Video => "video",
            MediaKind::Audio => "audio",
            MediaKind::Voice => "ptt",
            MediaKind::Document => "document",
            MediaKind::Sticker => "sticker",
        }
    }
}

/// What a ConsumerApplication carries, for the kinds Mosaik shows.
#[derive(Debug, Clone, PartialEq)]
pub enum Consumer {
    Text(MessageText),
    /// A text with a link preview.
    ExtendedText { text: MessageText, url: String, title: String, description: String },
    Media { kind: MediaKind, media: Media, caption: Option<MessageText>, file_name: Option<String>, view_once: bool },
    Location { point: Option<(f64, f64)>, name: String, address: String, live: bool },
    Contact { display_name: String },
    Reaction { key: MessageKey, text: String, timestamp_ms: i64 },
    Edit { key: MessageKey, text: MessageText, timestamp_ms: i64 },
    Revoke { key: MessageKey },
    Poll { name: String, options: Vec<String> },
    /// A kind not decoded here: its name, for logs and a placeholder.
    Other(&'static str),
}

impl Consumer {
    pub fn encode(&self) -> Vec<u8> {
        let mut w = W::new();
        w.msg(1, |p| match self {
            Consumer::Text(t) => p.msg(1, |c| c.msg(1, |m| t.encode(m))),
            Consumer::ExtendedText { text, url, title, description } => p.msg(1, |c| {
                c.msg(5, |m| {
                    m.msg(1, |t| text.encode(t));
                    if !url.is_empty() {
                        m.string(3, url);
                    }
                    if !description.is_empty() {
                        m.string(4, description);
                    }
                    if !title.is_empty() {
                        m.string(5, title);
                    }
                })
            }),
            Consumer::Reaction { key, text, timestamp_ms } => p.msg(1, |c| {
                c.msg(16, |m| {
                    m.msg(1, |k| key.encode(k));
                    m.string(2, text);
                    m.int(4, *timestamp_ms);
                })
            }),
            Consumer::Edit { key, text, timestamp_ms } => p.msg(1, |c| {
                c.msg(19, |m| {
                    m.msg(1, |k| key.encode(k));
                    m.msg(2, |t| text.encode(t));
                    m.int(3, *timestamp_ms);
                })
            }),
            Consumer::Revoke { key } => p.msg(2, |a| a.msg(1, |r| r.msg(1, |k| key.encode(k)))),
            Consumer::Media { kind, media, caption, file_name, .. } => p.msg(1, |c| {
                let field = match kind {
                    MediaKind::Image => 2,
                    MediaKind::Document => 7,
                    MediaKind::Audio | MediaKind::Voice => 8,
                    MediaKind::Video => 9,
                    MediaKind::Sticker => 12,
                };
                c.msg(field, |m| {
                    m.msg(1, |s| SubProtocol { payload: media.transport(*kind), version: 1 }.encode(s));
                    match kind {
                        MediaKind::Image | MediaKind::Video => {
                            if let Some(t) = caption.as_ref().filter(|t| !t.text.is_empty()) {
                                m.msg(2, |x| t.encode(x));
                            }
                        }
                        MediaKind::Document => {
                            if let Some(n) = file_name.as_ref().filter(|n| !n.is_empty()) {
                                m.string(2, n);
                            }
                        }
                        MediaKind::Voice => m.boolean(2, true),
                        _ => {}
                    }
                })
            }),
            // Sending other kinds is not supported yet; they encode as an empty content.
            _ => p.msg(1, |_| {}),
        });
        w.finish()
    }

    pub fn decode(buf: &[u8]) -> Res<Self> {
        let mut out = Consumer::Other("empty");
        each(buf, |n, v| {
            if n != 1 {
                return Ok(());
            }
            each(v.bytes(), |n, v| {
                match n {
                    1 => each(v.bytes(), |n, v| {
                        out = decode_content(n, v.bytes())?;
                        Ok(())
                    })?,
                    2 => each(v.bytes(), |n, v| {
                        if n == 1 {
                            let mut key = MessageKey::default();
                            each(v.bytes(), |n, v| {
                                if n == 1 {
                                    key = MessageKey::decode(v.bytes())?;
                                }
                                Ok(())
                            })?;
                            out = Consumer::Revoke { key };
                        }
                        Ok(())
                    })?,
                    3 => out = Consumer::Other("signal"),
                    4 => out = Consumer::Other("subprotocol"),
                    _ => {}
                }
                Ok(())
            })
        })?;
        Ok(out)
    }

    /// The `type` / `mediatype` / `edit` / `decrypt-fail` stanza attributes for sending it.
    pub fn stanza_attrs(&self) -> StanzaAttrs {
        let mut a = StanzaAttrs { kind: "text", ..Default::default() };
        match self {
            Consumer::Media { kind, .. } => {
                a.kind = "media";
                a.media_type = Some(kind.stanza_type());
            }
            Consumer::Location { .. } => {
                a.kind = "media";
                a.media_type = Some("location");
            }
            Consumer::Contact { .. } => {
                a.kind = "media";
                a.media_type = Some("vcard");
            }
            Consumer::Reaction { .. } => {
                a.kind = "reaction";
                a.decrypt_fail_hide = true;
            }
            Consumer::Edit { .. } => {
                a.edit = Some("1");
                a.decrypt_fail_hide = true;
            }
            Consumer::Revoke { key } => {
                a.edit = Some(if key.from_me { "7" } else { "8" });
                a.decrypt_fail_hide = true;
            }
            Consumer::Poll { .. } => a.kind = "poll",
            _ => {}
        }
        a
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct StanzaAttrs {
    pub kind: &'static str,
    pub media_type: Option<&'static str>,
    pub edit: Option<&'static str>,
    pub decrypt_fail_hide: bool,
}

fn media_of(buf: &[u8], kind: MediaKind, media_field: u32, caption_field: Option<u32>) -> Res<Consumer> {
    let mut media = Media::default();
    let mut caption = None;
    let mut file_name = None;
    let mut ptt = false;
    each(buf, |n, v| {
        if n == media_field {
            media = Media::from_transport(&SubProtocol::decode(v.bytes())?)?;
        } else if Some(n) == caption_field {
            caption = Some(MessageText::decode(v.bytes())?);
        } else if kind == MediaKind::Document && n == 2 {
            file_name = Some(v.string());
        } else if kind == MediaKind::Audio && n == 2 {
            ptt = v.u64() != 0;
        }
        Ok(())
    })?;
    let kind = if ptt { MediaKind::Voice } else { kind };
    Ok(Consumer::Media { kind, media, caption, file_name, view_once: false })
}

fn decode_location(buf: &[u8], live: bool) -> Res<Consumer> {
    let (mut lat, mut lng, mut name, mut address) = (None, None, String::new(), String::new());
    each(buf, |n, v| {
        match n {
            1 => each(v.bytes(), |n, v| {
                match n {
                    1 => lat = Some(v.f64()),
                    2 => lng = Some(v.f64()),
                    3 => name = v.string(),
                    _ => {}
                }
                Ok(())
            })?,
            2 if !live => address = v.string(),
            _ => {}
        }
        Ok(())
    })?;
    // Both given and on the map, else the point isn't known.
    let point = lat.zip(lng).filter(|(a, b): &(f64, f64)| a.abs() <= 90.0 && b.abs() <= 180.0);
    Ok(Consumer::Location { point, name, address, live })
}

fn decode_content(field: u32, buf: &[u8]) -> Res<Consumer> {
    Ok(match field {
        1 => Consumer::Text(MessageText::decode(buf)?),
        2 => media_of(buf, MediaKind::Image, 1, Some(2))?,
        3 => Consumer::Contact { display_name: String::new() },
        4 => decode_location(buf, false)?,
        5 => {
            let (mut text, mut url, mut title, mut description) = (MessageText::default(), String::new(), String::new(), String::new());
            each(buf, |n, v| {
                match n {
                    1 => text = MessageText::decode(v.bytes())?,
                    3 => url = v.string(),
                    4 => description = v.string(),
                    5 => title = v.string(),
                    _ => {}
                }
                Ok(())
            })?;
            Consumer::ExtendedText { text, url, title, description }
        }
        6 => Consumer::Other("status"),
        7 => media_of(buf, MediaKind::Document, 1, None)?,
        8 => media_of(buf, MediaKind::Audio, 1, None)?,
        9 => media_of(buf, MediaKind::Video, 1, Some(2))?,
        10 => {
            let mut display_name = String::new();
            each(buf, |n, v| {
                if n == 1 {
                    display_name = v.string();
                }
                Ok(())
            })?;
            Consumer::Contact { display_name }
        }
        11 => decode_location(buf, true)?,
        12 => media_of(buf, MediaKind::Sticker, 1, None)?,
        13 => Consumer::Other("group invite"),
        14 => {
            let mut out = Consumer::Other("view once");
            each(buf, |n, v| {
                let inner = match n {
                    1 => media_of(v.bytes(), MediaKind::Image, 1, Some(2))?,
                    2 => media_of(v.bytes(), MediaKind::Video, 1, Some(2))?,
                    _ => return Ok(()),
                };
                if let Consumer::Media { kind, media, caption, file_name, .. } = inner {
                    out = Consumer::Media { kind, media, caption, file_name, view_once: true };
                }
                Ok(())
            })?;
            out
        }
        16 => {
            let (mut key, mut text, mut ts) = (MessageKey::default(), String::new(), 0i64);
            each(buf, |n, v| {
                match n {
                    1 => key = MessageKey::decode(v.bytes())?,
                    2 => text = v.string(),
                    4 => ts = v.u64() as i64,
                    _ => {}
                }
                Ok(())
            })?;
            Consumer::Reaction { key, text, timestamp_ms: ts }
        }
        17 => {
            let (mut name, mut options) = (String::new(), vec![]);
            each(buf, |n, v| {
                match n {
                    2 => name = v.string(),
                    3 => each(v.bytes(), |n, v| {
                        if n == 1 {
                            options.push(v.string());
                        }
                        Ok(())
                    })?,
                    _ => {}
                }
                Ok(())
            })?;
            Consumer::Poll { name, options }
        }
        18 => Consumer::Other("poll vote"),
        19 => {
            let (mut key, mut text, mut ts) = (MessageKey::default(), MessageText::default(), 0i64);
            each(buf, |n, v| {
                match n {
                    1 => key = MessageKey::decode(v.bytes())?,
                    2 => text = MessageText::decode(v.bytes())?,
                    3 => ts = v.u64() as i64,
                    _ => {}
                }
                Ok(())
            })?;
            Consumer::Edit { key, text, timestamp_ms: ts }
        }
        _ => Consumer::Other("unknown"),
    })
}

/// Unwraps a decrypted `<enc v="3">` plaintext down to its consumer content.
#[derive(Debug, Clone, PartialEq)]
pub struct Decoded {
    pub transport: MessageTransport,
    pub application: Option<MessageApplication>,
    pub consumer: Option<Consumer>,
}

pub fn decode_armadillo(plaintext: &[u8]) -> Res<Decoded> {
    let transport = MessageTransport::decode(plaintext)?;
    let mut d = Decoded { transport, application: None, consumer: None };
    let Some(app) = d.transport.application.clone() else {
        return Ok(d);
    };
    match app.version {
        FB_MESSAGE_APPLICATION_VERSION => {
            let a = MessageApplication::decode(&app.payload)?;
            d.consumer = match &a.content {
                AppContent::Consumer(sub) => Some(Consumer::decode(&sub.payload)?),
                AppContent::Armadillo(_) => Some(Consumer::Other("armadillo")),
                AppContent::Other(name, _) => Some(Consumer::Other(name)),
                AppContent::None => None,
            };
            d.application = Some(a);
        }
        IG_MESSAGE_APPLICATION_VERSION => d.consumer = Some(Consumer::Other("instagram transport")),
        _ => return Err(PbError("unsupported application payload version")),
    }
    Ok(d)
}

/// Builds the MessageApplication bytes for a consumer message, with a fresh franking key
/// (sendfb.go SendFBMessage). Returns `(message application bytes, franking key)`.
pub fn build_application(consumer: &Consumer, quoted: Option<Quoted>) -> (Vec<u8>, Vec<u8>) {
    let mut key = vec![0u8; 32];
    let _ = getrandom::getrandom(&mut key);
    let app = MessageApplication {
        content: AppContent::Consumer(SubProtocol { payload: consumer.encode(), version: FB_CONSUMER_MESSAGE_VERSION }),
        metadata: AppMetadata { quoted, franking_key: Some(key.clone()), franking_version: Some(0), ..Default::default() },
    };
    (app.encode(), key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_without_its_point_is_not_at_zero_zero() {
        let f64s = |fields: &[(u8, f64)]| -> Vec<u8> {
            let mut inner = Vec::new();
            for (n, v) in fields {
                inner.push(n << 3 | 1);
                inner.extend_from_slice(&v.to_le_bytes());
            }
            let mut out = vec![1 << 3 | 2, inner.len() as u8];
            out.extend(inner);
            out
        };
        let point = |b: &[u8]| match decode_location(b, false).unwrap() {
            Consumer::Location { point, .. } => point,
            _ => panic!(),
        };
        assert_eq!(point(&f64s(&[(1, 0.0), (2, 0.0)])), Some((0.0, 0.0)));
        assert_eq!(point(&f64s(&[(1, 46.5), (2, 6.6)])), Some((46.5, 6.6)));
        assert_eq!(point(&f64s(&[(1, 46.5)])), None);
        assert_eq!(point(&f64s(&[(1, 460.5), (2, 6.6)])), None);
        assert_eq!(point(&[]), None);
    }

    fn wrap(consumer: &Consumer) -> Vec<u8> {
        let (app, _) = build_application(consumer, Some(Quoted { stanza_id: "Q1".into(), ..Default::default() }));
        MessageTransport {
            application: Some(SubProtocol { payload: app, version: FB_MESSAGE_APPLICATION_VERSION }),
            padding: Some(random_padding()),
            dsm: Some(DeviceSentMessage { destination_jid: "1@msgr".into(), phash: String::new() }),
            ..Default::default()
        }
        .encode()
    }

    #[test]
    fn text_roundtrips_through_all_layers() {
        let d = decode_armadillo(&wrap(&Consumer::Text(MessageText::plain("Test Mosaik 1")))).unwrap();
        assert_eq!(d.consumer, Some(Consumer::Text(MessageText::plain("Test Mosaik 1"))));
        let app = d.application.unwrap();
        assert_eq!(app.metadata.quoted.unwrap().stanza_id, "Q1");
        assert_eq!(app.metadata.franking_key.unwrap().len(), 32);
        assert_eq!(app.metadata.franking_version, Some(0));
        assert_eq!(d.transport.dsm.unwrap().destination_jid, "1@msgr");
        let pad = d.transport.padding.unwrap();
        assert!(!pad.is_empty() && pad.len() <= 15 && pad.iter().all(|b| *b as usize == pad.len()));
    }

    #[test]
    fn reaction_edit_revoke_roundtrip() {
        let key = MessageKey { remote_jid: "2@msgr".into(), from_me: true, id: "ABC".into(), participant: String::new() };
        for c in [
            Consumer::Reaction { key: key.clone(), text: "👍".into(), timestamp_ms: 1_700_000_000_000 },
            Consumer::Edit { key: key.clone(), text: MessageText::plain("fixed"), timestamp_ms: 5 },
            Consumer::Revoke { key: key.clone() },
        ] {
            assert_eq!(decode_armadillo(&wrap(&c)).unwrap().consumer, Some(c));
        }
        assert_eq!(Consumer::Revoke { key: key.clone() }.stanza_attrs().edit, Some("7"));
        assert_eq!(Consumer::Reaction { key, text: String::new(), timestamp_ms: 0 }.stanza_attrs().kind, "reaction");
    }

    #[test]
    fn skdm_only_transport_has_no_payload() {
        let t = MessageTransport {
            skdm: Some(SenderKeyDistribution { group_id: "123@g.us".into(), axolotl: vec![1, 2, 3] }),
            backup_directive: Some(BackupDirective { message_id: "M".into(), action: 1 }),
            ..Default::default()
        };
        let d = decode_armadillo(&t.encode()).unwrap();
        assert!(d.consumer.is_none() && d.transport.application.is_none());
        assert_eq!(d.transport.skdm.unwrap().axolotl, vec![1, 2, 3]);
        assert_eq!(d.transport.backup_directive.unwrap().action, 1);
    }

    #[test]
    fn image_media_fields_decode() {
        // ImageMessage { image: SubProtocol { payload: ImageTransport {...} }, caption }
        let mut wa_media = W::new();
        wa_media.msg(1, |i| {
            i.bytes(1, &[1; 32]);
            i.bytes(2, &[2; 32]);
            i.bytes(3, &[3; 32]);
            i.string(4, "/v/t62/abc");
            i.int(5, 1234);
        });
        wa_media.msg(2, |a| {
            a.uint(1, 4096);
            a.string(2, "image/jpeg");
        });
        let wa_media = wa_media.finish();
        let mut transport = W::new();
        transport.msg(1, |i| i.bytes(1, &wa_media));
        transport.msg(2, |a| {
            a.uint(1, 480);
            a.uint(2, 640);
        });
        let transport = transport.finish();
        let mut consumer = W::new();
        consumer.msg(1, |p| {
            p.msg(1, |c| {
                c.msg(2, |img| {
                    img.msg(1, |s| {
                        s.bytes(1, &transport);
                        s.int(2, 1);
                    });
                    img.msg(2, |t| t.string(1, "look"));
                })
            })
        });
        match Consumer::decode(&consumer.finish()).unwrap() {
            Consumer::Media { kind, media, caption, .. } => {
                assert_eq!(kind, MediaKind::Image);
                assert_eq!(media.direct_path, "/v/t62/abc");
                assert_eq!(media.media_key, vec![2; 32]);
                assert_eq!(media.file_length, 4096);
                assert_eq!(media.mimetype, "image/jpeg");
                assert_eq!((media.width, media.height), (640, 480));
                assert_eq!(caption.unwrap().text, "look");
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn known_bytes_of_a_text_consumer_message() {
        // ConsumerApplication{payload{content{messageText{text:"hi"}}}}
        assert_eq!(Consumer::Text(MessageText::plain("hi")).encode(), vec![0x0a, 0x08, 0x0a, 0x06, 0x0a, 0x04, 0x0a, 0x02, b'h', b'i']);
    }
}
