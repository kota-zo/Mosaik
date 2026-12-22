//! Binary gRPC-Web sync for ordinary chats delivered to the signed-in web session.
//! Only the CHAT content type reaches the text decoder. Other content remains opaque.

use std::fmt::Write;

pub(crate) type WireResult<T> = Result<T, &'static str>;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Method {
    SyncConversations,
    QueryConversations,
    DeltaSync,
    BatchDeltaSync,
    QueryMessageWindow,
}

#[derive(Default)]
pub(crate) struct SyncPage {
    pub conversations: Vec<Conversation>,
    pub messages: Vec<ChatMessage>,
    /// Remove only a previously known text in that conversation. An empty tombstone may lack its type.
    pub deleted_messages: Vec<(String, i64)>,
    pub sync_token: Option<Vec<u8>>,
    pub incomplete: bool,
    pub last_conversation: Option<(i64, String)>,
    pub reset_feed: bool,
    pub batch_members: usize,
    pub failed_batch_members: usize,
    pub failed_rooms: Vec<(String, bool)>,
    pub opaque_chats: usize,
    /// The lowest and highest message IDs the answer mentioned, read or not (a deleted or
    /// unreadable one counts): what part of a chat a window covered.
    pub span: Option<(i64, i64)>,
    /// Feed entries that could not be read (each skipped alone, the others kept).
    pub failed_entries: usize,
}

#[derive(Default)]
pub(crate) struct Conversation {
    pub id: String,
    pub title: Option<String>,
    pub participants: Vec<String>,
    pub is_group: Option<bool>,
    pub version: Option<i64>,
    pub last_event_ms: Option<i64>,
    pub deleted: bool,
    /// Per-participant read high-watermark message ID (`(user_id, max_read_msg_id)`).
    pub watermarks: Vec<(String, i64)>,
    /// Current account's read watermark from FeedEntry field 18.
    pub my_watermark: Option<i64>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ChatBody {
    Text(String),
    DeviceEncrypted,
    /// Encrypted for a group, with an epoch whose key isn't here (see kraken.rs).
    GroupEncrypted,
    Snap {
        content_id: String,
        location_id: u64,
        key: Vec<u8>,
        iv: Vec<u8>,
        is_video: bool,
        has_audio: bool,
        duration_ms: i64,
        width: u32,
        height: u32,
        viewable: bool,
        save_policy: u64,
        /// The Snap's timer: `Some(0)` with no time limit, `Some(n)` seconds, `None` unknown
        /// (or a video played once).
        timer_secs: Option<u32>,
    },
    Media {
        content_id: String,
        location_id: u64,
        key: Vec<u8>,
        iv: Vec<u8>,
        is_video: bool,
        width: u32,
        height: u32,
    },
    VoiceNote {
        content_id: String,
        location_id: u64,
        key: Vec<u8>,
        iv: Vec<u8>,
        duration_ms: i64,
    },
    /// A sticker someone made (a cut-out photo): an encrypted picture.
    Sticker {
        content_id: String,
        location_id: u64,
        key: Vec<u8>,
        iv: Vec<u8>,
        width: u32,
        height: u32,
    },
    /// Several photos or videos sent as one message, in their order.
    Gallery(Vec<ChatBody>),
    Status(String),
    /// A status Snapchat's own app doesn't show (what it was, for logs): stored hidden.
    Hidden(&'static str),
}

pub(crate) struct ChatMessage {
    pub conversation_id: String,
    pub id: i64,
    pub sender_id: String,
    pub created_at_ms: i64,
    pub read_at_ms: i64,
    pub body: ChatBody,
    pub read_by: Vec<String>,
    pub released_by: Vec<String>,
    pub saved_by: Vec<String>,
    pub quoted_message_id: Option<i64>,
    /// Who reacted, and the emoji of each reaction.
    pub reactions: Vec<(String, String)>,
}

#[derive(Clone, Copy)]
pub(crate) enum Value<'a> {
    Varint(u64),
    Bytes(&'a [u8]),
    /// A fixed64 or fixed32, as its bytes on the wire (little-endian).
    Fixed(&'a [u8]),
}

impl<'a> Value<'a> {
    pub(super) fn bytes(self) -> WireResult<&'a [u8]> {
        match self {
            Self::Bytes(b) => Ok(b),
            _ => Err("unexpected protobuf wire type"),
        }
    }

    fn uint(self) -> WireResult<u64> {
        match self {
            Self::Varint(n) => Ok(n),
            _ => Err("unexpected protobuf wire type"),
        }
    }
}

fn take<'a>(input: &mut &'a [u8], size: usize) -> WireResult<&'a [u8]> {
    let (value, rest) = input.split_at_checked(size).ok_or("truncated field")?;
    *input = rest;
    Ok(value)
}

fn read_varint(input: &mut &[u8]) -> WireResult<u64> {
    let mut value = 0;
    for shift in (0..70).step_by(7) {
        let byte = take(input, 1)?[0];
        if shift == 63 && byte > 1 {
            return Err("varint overflow");
        }
        value |= u64::from(byte & 127) << shift;
        if byte & 128 == 0 {
            return Ok(value);
        }
    }
    Err("invalid varint")
}

pub(crate) struct Fields<'a>(&'a [u8]);

impl<'a> Fields<'a> {
    pub(crate) fn new(bytes: &'a [u8]) -> Self {
        Self(bytes)
    }

    fn field(&mut self) -> WireResult<(u32, Value<'a>)> {
        let tag = read_varint(&mut self.0)?;
        if tag >> 3 == 0 || tag >> 3 >= 1 << 29 {
            return Err("invalid protobuf field number");
        }
        let value = match tag & 7 {
            0 => Value::Varint(read_varint(&mut self.0)?),
            2 => {
                let len = usize::try_from(read_varint(&mut self.0)?).map_err(|_| "field too large")?;
                Value::Bytes(take(&mut self.0, len)?)
            }
            1 | 5 => {
                Value::Fixed(take(&mut self.0, if tag & 7 == 1 { 8 } else { 4 })?)
            }
            _ => return Err("unsupported protobuf wire type"),
        };
        Ok(((tag >> 3) as u32, value))
    }
}

impl<'a> Iterator for Fields<'a> {
    type Item = WireResult<(u32, Value<'a>)>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.0.is_empty() {
            return None;
        }
        let field = self.field();
        if field.is_err() {
            self.0 = &[];
        }
        Some(field)
    }
}

pub(super) fn only(data: &[u8], number: u32) -> WireResult<Option<Value<'_>>> {
    let mut found = None;
    for field in Fields::new(data) {
        let (n, value) = field?;
        if n == number && found.replace(value).is_some() {
            return Err("ambiguous scalar field");
        }
    }
    Ok(found)
}

pub(super) fn bytes(data: &[u8], number: u32) -> WireResult<Option<&[u8]>> {
    only(data, number)?.map(Value::bytes).transpose()
}

pub(super) fn number(data: &[u8], tag: u32) -> WireResult<Option<i64>> {
    only(data, tag)?
        .map(|v| i64::try_from(v.uint()?).map_err(|_| "integer out of range"))
        .transpose()
}

fn string(data: &[u8], number: u32) -> WireResult<Option<String>> {
    bytes(data, number)?
        .filter(|v| !v.is_empty())
        .map(|v| str::from_utf8(v).map(str::to_owned).map_err(|_| "invalid UTF-8"))
        .transpose()
}

pub(crate) fn uuid_string(raw: &[u8]) -> Option<String> {
    if raw.len() != 16 || raw.iter().all(|b| *b == 0) {
        return None;
    }
    let mut id = String::with_capacity(36);
    for (i, b) in raw.iter().enumerate() {
        if matches!(i, 4 | 6 | 8 | 10) {
            id.push('-');
        }
        write!(id, "{b:02x}").expect("String formatting");
    }
    Some(id)
}

fn uuid(data: &[u8]) -> WireResult<Option<String>> {
    Ok(bytes(data, 1)?.and_then(uuid_string))
}

fn id_at(data: &[u8], number: u32) -> WireResult<Option<String>> {
    uuid(bytes(data, number)?.unwrap_or_default())
}

fn group(data: &[u8], tag: u32) -> WireResult<Option<bool>> {
    Ok(match number(data, tag)?.unwrap_or_default() {
        0 => Some(false),
        1 => Some(true),
        _ => None,
    })
}

fn participants(data: &[u8], field: u32, nested: bool) -> WireResult<Vec<String>> {
    let mut ids = Vec::new();
    for pair in Fields::new(data) {
        let (n, v) = pair?;
        if n == field {
            let id = if nested {
                id_at(v.bytes()?, 1)?
            } else {
                uuid(v.bytes()?)?
            };
            if let Some(id) = id {
                ids.push(id);
            }
        }
    }
    Ok(ids)
}

fn feed_entry(data: &[u8]) -> WireResult<Option<Conversation>> {
    let versions = bytes(data, 1)?.unwrap_or_default();
    let Some(id) = id_at(versions, 1)? else {
        return Ok(None);
    };
    Ok(Some(Conversation {
        id,
        title: string(data, 9)?,
        participants: participants(data, 7, false)?,
        is_group: group(data, 8)?,
        version: number(versions, 2)?,
        last_event_ms: number(data, 3)?,
        deleted: number(data, 4)?.unwrap_or_default() != 0,
        watermarks: Vec::new(),
        my_watermark: number(data, 18)?.filter(|n| *n > 0),
    }))
}

/// The oldest chat of a feed page as Snapchat's own client keeps it to ask for the older ones
/// (`oldest_modified_timestamp` + `oldest_client_conversation_id`): the entry with the oldest
/// last-change time, the conversation ID breaking ties. Entries without a time don't count.
pub(crate) fn oldest_entry(conversations: &[Conversation]) -> Option<(i64, String)> {
    conversations
        .iter()
        .filter_map(|c| c.last_event_ms.filter(|t| *t > 0).map(|t| (t, c.id.clone())))
        .min()
}

pub(crate) fn decode_text_contents(plain: &[u8]) -> WireResult<Option<String>> {
    let mut text = None;
    for field in Fields::new(plain) {
        let (n, v) = field?;
        match n {
            2 => text = string(v.bytes()?, 1)?,
            3..=24 => text = None, // Another Contents oneof arm.
            _ => {}
        }
    }
    Ok(text)
}

#[cfg(test)]
fn unencrypted_chat(envelope: &[u8]) -> WireResult<Option<ChatBody>> {
    let Some(mode) = bytes(envelope, 3)? else {
        return Ok(None);
    };
    // Only an explicit empty "none" arm establishes plaintext.
    let mut fields = Fields::new(mode);
    if !matches!(fields.next(), Some(Ok((1, Value::Bytes([]))))) || fields.next().is_some() {
        return Ok(None);
    }
    Ok(decode_text_contents(bytes(envelope, 4)?.unwrap_or_default())?.map(ChatBody::Text))
}

type TextDecoder<'a> = &'a dyn Fn(&[u8], &[u8], &[u8]) -> WireResult<Option<ChatBody>>;

#[allow(dead_code)]
pub(super) fn chat(data: &[u8], page: &mut SyncPage, decode: TextDecoder<'_>) -> WireResult<()> {
    chat_inner(data, page, decode, true)
}

fn chat_inner(data: &[u8], page: &mut SyncPage, decode: TextDecoder<'_>, only_text_kind: bool) -> WireResult<()> {
    let envelope = bytes(data, 4)?;
    if only_text_kind
        && let Some(envelope) = envelope
            && number(envelope, 2)? != Some(1) {
                return Ok(());
            }
    let meta = bytes(data, 6)?.unwrap_or_default();
    let destination = bytes(data, 3)?.unwrap_or_default();
    if only(destination, 2)?.is_some() || only(destination, 3)?.is_some() {
        return Ok(());
    }
    let Some(conversation_id) = id_at(bytes(destination, 1)?.unwrap_or_default(), 1)? else {
        return Ok(());
    };
    let Some(id) = number(data, 1)?.filter(|n| *n > 0) else {
        return Ok(());
    };
    page.span = Some(page.span.map_or((id, id), |(lo, hi)| (lo.min(id), hi.max(id))));
    if number(meta, 3)?.unwrap_or_default() != 0 {
        page.deleted_messages.push((conversation_id, id));
        return Ok(());
    }
    let Some(envelope) = envelope else {
        return Ok(());
    };
    if only(meta, 13)?.is_some() {
        return Ok(());
    }
    let sender_raw = bytes(bytes(data, 2)?.unwrap_or_default(), 1)?.unwrap_or_default();
    let Some(sender_id) = uuid_string(sender_raw) else {
        return Ok(());
    };
    let Some(created_at_ms) = number(meta, 1)?.filter(|n| *n > 0) else {
        return Ok(());
    };
    let read_at_ms = number(meta, 2).ok().flatten().unwrap_or(0);
    let read_by = participants(meta, 4, false).unwrap_or_default();
    let released_by = participants(meta, 5, false).unwrap_or_default();
    let saved_by = participants(meta, 6, false).unwrap_or_default();
    let quoted_message_id = bytes(meta, 12)
        .ok()
        .flatten()
        .and_then(|q| number(q, 1).ok().flatten())
        .filter(|n| *n > 0);
    let mut reactions = Vec::new();
    for pair in Fields::new(meta).flatten() {
        if pair.0 == 14
            && let Value::Bytes(rx) = pair.1 {
                let who = id_at(rx, 1).ok().flatten();
                let emoji = bytes(rx, 2)
                    .ok()
                    .flatten()
                    .and_then(|rc| bytes(rc, 1).ok().flatten().or(Some(rc)))
                    .and_then(reaction_emoji);
                if let (Some(who), Some(emoji)) = (who, emoji) {
                    reactions.push((who, emoji));
                }
            }
    }
    if let Ok(Some(body)) = decode(envelope, destination, sender_raw) {
        page.messages.push(ChatMessage {
            conversation_id,
            sender_id,
            id,
            created_at_ms,
            read_at_ms,
            body,
            read_by,
            released_by,
            saved_by,
            quoted_message_id,
            reactions,
        });
    } else {
        page.opaque_chats += 1;
    }
    Ok(())
}

fn delta(data: &[u8], page: &mut SyncPage, decode: TextDecoder<'_>, only_text_kind: bool) -> WireResult<()> {
    let mut metadata = None;
    let mut entry = None;
    for field in Fields::new(data) {
        let (n, v) = field?;
        match n {
            3 | 8 => metadata = Some((n, v.bytes()?)),
            // One unreadable message is skipped (counted), not the whole delta with it.
            4 => {
                if v.bytes().and_then(|b| chat_inner(b, page, decode, only_text_kind)).is_err() {
                    page.opaque_chats += 1;
                }
            }
            6 => entry = feed_entry(v.bytes()?)?,
            7 => entry = None,
            _ => {}
        }
    }
    if let Some((n, meta)) = metadata
        && let Some(id) = id_at(meta, 1)? {
            if entry.as_ref().is_some_and(|c| c.id != id) {
                return Err("inconsistent conversation metadata");
            }
            let c = entry.get_or_insert_with(|| Conversation {
                id,
                ..Default::default()
            });
            if n == 3 {
                if let Some(title) = string(meta, 2)? {
                    c.title = Some(title);
                }
                let members = participants(meta, 3, true)?;
                if !members.is_empty() {
                    c.participants = members;
                }
                // Extract per-participant read high-watermark message IDs (`meta.f3 -> (f1=uuid, f4=watermark)`).
                for pair in Fields::new(meta).flatten() {
                    if pair.0 == 3
                        && let Value::Bytes(p) = pair.1
                            && let (Ok(Some(uid)), Ok(Some(wm))) = (id_at(p, 1), number(p, 4))
                                && wm > 0 {
                                    c.watermarks.push((uid, wm));
                                }
                }
                c.is_group = group(meta, 6)?;
                c.version = number(meta, 5)?.or(c.version);
            } else {
                c.version = number(meta, 2)?.or(c.version);
            }
        }
    page.conversations.extend(entry);
    Ok(())
}

/// The chat a batch member's delta is about, read from its metadata alone.
fn member_room(data: &[u8]) -> Option<String> {
    Fields::new(data).flatten().find_map(|(n, v)| match (n, v) {
        (3 | 8, Value::Bytes(meta)) => id_at(meta, 1).ok().flatten(),
        _ => None,
    })
}

pub(super) fn frame<'a>(data: &mut &'a [u8]) -> WireResult<(u8, &'a [u8])> {
    let header = take(data, 5)?;
    let size = u32::from_be_bytes(header[1..].try_into().map_err(|_| "invalid frame header")?);
    Ok((header[0], take(data, size as usize)?))
}

pub(crate) fn unary(mut body: &[u8]) -> WireResult<&[u8]> {
    let (flag, message) = frame(&mut body)?;
    // Trailers alone: Snapchat refused the call; its status and words go to the log (never
    // anything of the request).
    if flag == 0x80 {
        let text = String::from_utf8_lossy(message);
        let field = |name: &str| {
            text.lines()
                .find_map(|l| l.split_once(':').filter(|(k, _)| k.trim().eq_ignore_ascii_case(name)).map(|(_, v)| v.trim().to_string()))
                .unwrap_or_default()
        };
        log::warn!("snapchat: call refused, grpc-status {}, message {:?}", field("grpc-status"), field("grpc-message").chars().take(200).collect::<String>());
        return Err("Snapchat refused the call");
    }
    if flag != 0 {
        return Err("expected an uncompressed data frame");
    }
    let (flag, trailers) = frame(&mut body)?;
    if flag != 0x80 || !body.is_empty() {
        return Err("invalid final trailer");
    }
    let mut ok = None;
    for line in str::from_utf8(trailers)
        .map_err(|_| "invalid trailer encoding")?
        .lines()
    {
        let (key, val) = line.split_once(':').ok_or("invalid trailer")?;
        if key.eq_ignore_ascii_case("grpc-status") && ok.replace(val.trim() == "0").is_some() {
            return Err("duplicate gRPC status");
        }
    }
    if ok != Some(true) {
        return Err("sync response was unsuccessful");
    }
    Ok(message)
}

#[cfg(test)]
pub(crate) fn decode_response(method: Method, grpc_web: &[u8]) -> WireResult<SyncPage> {
    decode_response_with(method, grpc_web, unencrypted_chat)
}

#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn decode_response_with(
    method: Method,
    grpc_web: &[u8],
    decode: impl Fn(&[u8]) -> WireResult<Option<ChatBody>>,
) -> WireResult<SyncPage> {
    decode_response_mode(method, grpc_web, |env, _, _| decode(env), true)
}

#[allow(dead_code)]
pub(crate) fn decode_response_full(
    method: Method,
    grpc_web: &[u8],
    decode: impl Fn(&[u8]) -> WireResult<Option<ChatBody>>,
) -> WireResult<SyncPage> {
    decode_response_mode(method, grpc_web, |env, _, _| decode(env), false)
}

pub(crate) fn decode_response_full_dest(
    method: Method,
    grpc_web: &[u8],
    decode: impl Fn(&[u8], &[u8], &[u8]) -> WireResult<Option<ChatBody>>,
) -> WireResult<SyncPage> {
    decode_response_mode(method, grpc_web, decode, false)
}

fn decode_response_mode(
    method: Method,
    grpc_web: &[u8],
    decode: impl Fn(&[u8], &[u8], &[u8]) -> WireResult<Option<ChatBody>>,
    only_text_kind: bool,
) -> WireResult<SyncPage> {
    let data = unary(grpc_web)?;
    let mut page = SyncPage::default();
    match method {
        Method::SyncConversations | Method::QueryConversations => {
            // The query response uses noMore (proto3 default false) rather than incomplete.
            let query = method == Method::QueryConversations;
            page.incomplete = query;
            for field in Fields::new(data) {
                let (n, v) = field?;
                match (query, n) {
                    // One unreadable feed entry is skipped (counted), not the page with it:
                    // the chats after it would never be listed otherwise.
                    (_, 1) => match v.bytes().and_then(feed_entry) {
                        Ok(entry) => page.conversations.extend(entry),
                        Err(_) => page.failed_entries += 1,
                    },
                    (false, 2) | (true, 3) => page.sync_token = Some(v.bytes()?.to_vec()),
                    (false, 3) => page.reset_feed = v.uint()? != 0,
                    (false, 5) => page.incomplete = v.uint()? != 0,
                    (true, 2) => page.incomplete = v.uint()? == 0,
                    (false, 6) | (true, 4) => {
                        let marker = v.bytes()?;
                        page.last_conversation = number(marker, 1)?.zip(id_at(marker, 2)?);
                    }
                    _ => {}
                }
            }
        }
        Method::DeltaSync => delta(data, &mut page, &decode, only_text_kind)?,
        Method::QueryMessageWindow => {
            for field in Fields::new(data) {
                let (n, v) = field?;
                if n == 1 && v.bytes().and_then(|b| chat_inner(b, &mut page, &decode, only_text_kind)).is_err() {
                    page.opaque_chats += 1;
                }
            }
        }
        Method::BatchDeltaSync => {
            for field in Fields::new(data) {
                let (n, v) = field?;
                if n != 1 {
                    continue;
                }
                page.batch_members += 1;
                let member = || -> WireResult<Option<(u32, &[u8])>> {
                    let mut result = None;
                    for arm in Fields::new(v.bytes()?) {
                        let (kind, value) = arm?;
                        if (1..=3).contains(&kind) {
                            result = Some((kind, value.bytes()?));
                        }
                    }
                    Ok(result)
                };
                // One that can't even be opened fails alone too.
                match member().unwrap_or(None) {
                    // A member that can't be read fails alone (its chat tried again later).
                    Some((1, d)) => {
                        let mut one = SyncPage::default();
                        if delta(d, &mut one, &decode, only_text_kind).is_ok() {
                            page.conversations.append(&mut one.conversations);
                            page.messages.append(&mut one.messages);
                            page.deleted_messages.append(&mut one.deleted_messages);
                            page.opaque_chats += one.opaque_chats;
                        } else {
                            page.failed_batch_members += 1;
                            if let Some(id) = member_room(d) {
                                page.failed_rooms.push((id, true));
                            }
                        }
                    }
                    Some((3, _)) => {}
                    Some((2, failure)) => {
                        page.failed_batch_members += 1;
                        if let Ok(Some(id)) = id_at(failure, 1) {
                            page.failed_rooms
                                .push((id, number(failure, 3).ok().flatten().unwrap_or_default() != 0));
                        }
                    }
                    _ => page.failed_batch_members += 1,
                }
            }
        }
    }
    Ok(page)
}

fn put_varint(out: &mut Vec<u8>, mut value: u64) {
    while value >= 128 {
        out.push((value as u8) | 128);
        value >>= 7;
    }
    out.push(value as u8);
}

pub(crate) fn put_num(out: &mut Vec<u8>, tag: u32, value: u64) {
    put_varint(out, u64::from(tag) << 3);
    put_varint(out, value);
}

pub(crate) fn put_bytes(out: &mut Vec<u8>, tag: u32, value: &[u8]) {
    put_varint(out, u64::from(tag) << 3 | 2);
    put_varint(out, value.len() as u64);
    out.extend_from_slice(value);
}

pub(crate) fn raw_id(id: &str) -> WireResult<[u8; 16]> {
    let chars = id.as_bytes();
    if chars.len() != 36 {
        return Err("invalid UUID");
    }
    let mut digits = Vec::with_capacity(32);
    for (i, &b) in chars.iter().enumerate() {
        if matches!(i, 8 | 13 | 18 | 23) {
            if b != b'-' {
                return Err("invalid UUID");
            }
        } else {
            digits.push(char::from(b).to_digit(16).ok_or("invalid UUID")? as u8);
        }
    }
    if digits.iter().all(|n| *n == 0) {
        return Err("empty UUID");
    }
    let mut raw = [0u8; 16];
    for (dest, pair) in raw.iter_mut().zip(digits.chunks_exact(2)) {
        *dest = pair[0] << 4 | pair[1];
    }
    Ok(raw)
}

pub(crate) fn put_id(out: &mut Vec<u8>, tag: u32, id: &str) -> WireResult<()> {
    let mut wrapped = Vec::new();
    put_bytes(&mut wrapped, 1, &raw_id(id)?);
    put_bytes(out, tag, &wrapped);
    Ok(())
}

pub(crate) fn packet(message: Vec<u8>) -> WireResult<Vec<u8>> {
    let size = u32::try_from(message.len()).map_err(|_| "request too large")?;
    let mut out = Vec::with_capacity(5 + message.len());
    out.push(0);
    out.extend_from_slice(&size.to_be_bytes());
    out.extend_from_slice(&message);
    Ok(out)
}

/// Pass the previous SyncConversations response token unchanged when continuing.
pub(crate) fn conversations_request(
    self_id: &str,
    cursor: Option<&[u8]>,
    versions: &[(&str, i64)],
) -> WireResult<Vec<u8>> {
    if cursor.is_some_and(<[u8]>::is_empty) {
        return Err("empty sync cursor");
    }
    let mut data = Vec::new();
    put_id(&mut data, 1, self_id)?;
    put_bytes(&mut data, 2, cursor.unwrap_or(b"useV4"));
    for &(id, version) in versions {
        let version = u64::try_from(version).map_err(|_| "negative conversation version")?;
        let mut info = Vec::new();
        put_id(&mut info, 1, id)?;
        if version > 0 {
            put_num(&mut info, 2, version);
        }
        put_bytes(&mut data, 3, &info);
    }
    let mut reason = Vec::new();
    if cursor.is_some() {
        put_num(&mut reason, 2, 8);
    }
    put_bytes(&mut data, 4, &reason);
    put_num(&mut data, 5, 1);
    packet(data)
}

/// Continue a partial feed using both parts of its oldest-conversation marker.
pub(crate) fn query_request(self_id: &str, cursor: &[u8], oldest: (i64, &str), page_size: u32) -> WireResult<Vec<u8>> {
    if cursor.is_empty() || oldest.0 <= 0 || page_size == 0 || page_size > i32::MAX as u32 {
        return Err("invalid conversation page parameters");
    }
    let mut marker = Vec::new();
    put_num(&mut marker, 1, oldest.0 as u64);
    put_id(&mut marker, 2, oldest.1)?;
    let mut data = Vec::new();
    put_id(&mut data, 1, self_id)?;
    put_num(&mut data, 3, u64::from(page_size));
    put_bytes(&mut data, 4, &marker);
    put_bytes(&mut data, 5, cursor);
    packet(data)
}

fn delta_payload(self_id: &str, room_id: &str, peer: Option<&str>, version: i64) -> WireResult<Vec<u8>> {
    let mut request = Vec::new();
    let version = u64::try_from(version).map_err(|_| "negative conversation version")?;
    if version > 0 {
        put_num(&mut request, 1, version);
    }
    put_id(&mut request, 2, room_id)?;
    put_id(&mut request, 4, self_id)?;
    if let Some(id) = peer {
        put_id(&mut request, 6, id)?;
    }
    put_num(&mut request, 7, 1);
    Ok(request)
}

pub(crate) fn delta_request(self_id: &str, room_id: &str, peer: Option<&str>, version: i64) -> WireResult<Vec<u8>> {
    packet(delta_payload(self_id, room_id, peer, version)?)
}

/// Each requested room contains its conversation ID, optional DM peer and starting version.
pub(crate) fn batch_delta_request(self_id: &str, rooms: &[(&str, Option<&str>, i64)]) -> WireResult<Vec<u8>> {
    if rooms.is_empty() {
        return Err("no conversations requested");
    }
    let mut data = Vec::new();
    for &(room, peer, version) in rooms {
        put_bytes(&mut data, 1, &delta_payload(self_id, room, peer, version)?);
    }
    packet(data)
}

#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum UpdateKind {
    Read,
    Release,
    Save,
    Unsave,
    Erase,
    Replay,
    /// One of Snapchat's own reactions (see [`emoji_to_intent`]).
    React(i64),
    /// Any other emoji.
    ReactEmoji(EmojiText),
    /// Our reaction taken back: which one it was (see [`unreact_kind`]).
    Unreact(i64),
    UnreactEmoji(EmojiText),
}

impl UpdateKind {
    /// A name for logs (never with an ID or a content).
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Read => "open",
            Self::Release => "release",
            Self::Save => "save",
            Self::Unsave => "unsave",
            Self::Erase => "erase",
            Self::Replay => "replay",
            Self::React(_) | Self::ReactEmoji(_) => "react",
            Self::Unreact(_) | Self::UnreactEmoji(_) => "unreact",
        }
    }
}

/// Build a gRPC-Web `CreateContentMessageRequest` for an ordinary CHAT message.
/// When `clear_eel` is `Some((ciphertext, iv, key))`, uses `ClearTextEelKeyEncryption` (arm 6);
/// otherwise sends `Contents` directly with `EnvelopeEncryption::None` (arm 1).
#[allow(dead_code)]
pub(crate) fn create_text_request(
    self_id: &str,
    conversation_id: &str,
    current_version: i64,
    resolution_id: u64,
    attempt_id: &str,
    text: &str,
    reply_to_id: Option<i64>,
    clear_eel: Option<(&[u8], &[u8; 12], &[u8; 16])>,
) -> WireResult<Vec<u8>> {
    if resolution_id == 0 || text.is_empty() {
        return Err("invalid Snapchat message parameters");
    }
    let mut contents = Vec::new();
    let mut text_msg = Vec::new();
    put_bytes(&mut text_msg, 1, text.as_bytes());
    put_bytes(&mut contents, 2, &text_msg);

    let mut enc = Vec::new();
    let mut dest_enc = Vec::new();
    let payload: &[u8];
    if let Some((ct, iv, key)) = clear_eel {
        let mut params = Vec::new();
        put_bytes(&mut params, 1, iv);
        put_bytes(&mut params, 2, key);
        put_bytes(&mut enc, 6, &params);
        put_bytes(&mut dest_enc, 6, &[]);
        payload = ct;
    } else {
        put_bytes(&mut enc, 1, &[]);
        put_bytes(&mut dest_enc, 1, &[]);
        payload = &contents;
    }

    let mut conv_dest = Vec::new();
    put_id(&mut conv_dest, 1, conversation_id)?;
    if current_version > 0 {
        put_num(&mut conv_dest, 2, current_version as u64);
    }
    let mut dest = Vec::new();
    put_bytes(&mut dest, 1, &conv_dest);
    put_bytes(&mut dest, 99, &dest_enc);

    let mut envelope = Vec::new();
    put_num(&mut envelope, 2, 1); // ContentType::CHAT
    put_bytes(&mut envelope, 3, &enc);
    put_bytes(&mut envelope, 4, payload);
    put_num(&mut envelope, 7, 2); // SavePolicy::LIFETIME

    let mut req = Vec::new();
    put_id(&mut req, 1, self_id)?;
    put_num(&mut req, 2, resolution_id);
    put_bytes(&mut req, 3, &dest);
    put_bytes(&mut req, 4, &envelope);
    if let Some(qid) = reply_to_id.filter(|id| *id > 0) {
        let mut reply_info = Vec::new();
        put_num(&mut reply_info, 1, qid as u64);
        let mut feature = Vec::new();
        put_bytes(&mut feature, 6, &reply_info); // FeatureAttachment.replyMessageInfo
        put_bytes(&mut req, 6, &feature);
    }
    let mut blizzard = Vec::new();
    put_id(&mut blizzard, 1, attempt_id)?;
    put_bytes(&mut req, 8, &blizzard);
    packet(req)
}

/// Encode `Contents { text = Text { text } }` bytes for encryption before calling `create_text_request`.
#[allow(dead_code)]
pub(crate) fn encode_text_contents(text: &str) -> Vec<u8> {
    let mut text_msg = Vec::new();
    put_bytes(&mut text_msg, 1, text.as_bytes());
    let mut contents = Vec::new();
    put_bytes(&mut contents, 2, &text_msg);
    contents
}

/// Build a gRPC-Web `UpdateContentMessageRequest`:
/// `{1: random, 2: conversation version, 3: {1: self, 2: message_id, 3: conversation, <action>, 14: now_ms}}`.
/// Checked against Snapchat Web (2026-11-23, again 2026-12-02 on a received Snap): opening a
/// Snap sends action field 4 for that one message only; its replay is the same request with
/// field 13 instead, sent when the Snap is opened the second time (the "Replay" button itself
/// sends nothing, and closing a Snap sends nothing either: field 5 is never used on close).
/// Erase and the reactions are not re-checked yet. A save needs [save_message_request].
pub(crate) fn update_message_request(
    self_id: &str,
    conversation_id: &str,
    current_version: i64,
    message_id: i64,
    resolution_id: u64,
    now_ms: i64,
    kind: UpdateKind,
) -> WireResult<Vec<u8>> {
    if kind == UpdateKind::Save {
        return Err("a Snapchat save needs the message's encryption");
    }
    update_request(self_id, conversation_id, current_version, message_id, resolution_id, now_ms, kind, &[])
}

/// Saves a message in the chat: action 6 is `{1: encryption}`, what the message is kept under
/// from then on (see `chat_text::save_encryption`), or `{}` for one in clear (`encryption`
/// empty), as Snapchat Web saves them.
pub(crate) fn save_message_request(
    self_id: &str,
    conversation_id: &str,
    current_version: i64,
    message_id: i64,
    resolution_id: u64,
    now_ms: i64,
    encryption: &[u8],
) -> WireResult<Vec<u8>> {
    update_request(self_id, conversation_id, current_version, message_id, resolution_id, now_ms, UpdateKind::Save, encryption)
}

#[allow(clippy::too_many_arguments)]
fn update_request(
    self_id: &str,
    conversation_id: &str,
    current_version: i64,
    message_id: i64,
    resolution_id: u64,
    now_ms: i64,
    kind: UpdateKind,
    encryption: &[u8],
) -> WireResult<Vec<u8>> {
    if resolution_id == 0 || message_id <= 0 {
        return Err("invalid Snapchat update parameters");
    }
    let mut action = Vec::new();
    put_id(&mut action, 1, self_id)?;
    put_num(&mut action, 2, message_id as u64);
    put_id(&mut action, 3, conversation_id)?;
    match kind {
        UpdateKind::Read => put_bytes(&mut action, 4, &[]),
        UpdateKind::Release => put_bytes(&mut action, 5, &[]),
        UpdateKind::Save => {
            let mut save = Vec::new();
            if !encryption.is_empty() {
                put_bytes(&mut save, 1, encryption);
            }
            put_bytes(&mut action, 6, &save);
        }
        UpdateKind::Unsave => put_bytes(&mut action, 7, &[]),
        UpdateKind::Erase => put_bytes(&mut action, 8, &[]),
        UpdateKind::Replay => put_bytes(&mut action, 13, &[]),
        UpdateKind::React(_) | UpdateKind::ReactEmoji(_) | UpdateKind::Unreact(_) | UpdateKind::UnreactEmoji(_) => {
            let mut rtype = Vec::new();
            match &kind {
                UpdateKind::ReactEmoji(emoji) | UpdateKind::UnreactEmoji(emoji) => put_bytes(&mut rtype, 2, emoji.as_str().as_bytes()),
                UpdateKind::React(intent) | UpdateKind::Unreact(intent) => put_num(&mut rtype, 1, *intent as u64),
                _ => {}
            }
            let mut reaction = Vec::new();
            put_bytes(&mut reaction, 1, &rtype);
            if matches!(kind, UpdateKind::React(_) | UpdateKind::ReactEmoji(_)) {
                // `{1: {1: reaction}, 2: 1}`; taken back, `{1: reaction}`.
                let mut add = Vec::new();
                put_bytes(&mut add, 1, &reaction);
                put_num(&mut add, 2, 1); // where it was chosen: the message's menu
                put_bytes(&mut action, 16, &add);
            } else {
                put_bytes(&mut action, 17, &reaction);
            }
        }
    }
    if now_ms > 0 {
        put_num(&mut action, 14, now_ms as u64);
    }
    let mut req = Vec::new();
    put_num(&mut req, 1, resolution_id);
    if current_version > 0 {
        put_num(&mut req, 2, current_version as u64);
    }
    put_bytes(&mut req, 3, &action);
    packet(req)
}

/// Reads the answer to a write: the conversation version it left and whether Snapchat took it.
/// `UpdateContentMessage` answers `{2: version, 3: success}`, `UpdateConversation` answers
/// `{3: {1: version, 2: success}}` (checked on Snapchat Web, 2026-11-23).
pub(crate) fn write_result(raw: &[u8], conversation: bool) -> WireResult<(Option<i64>, bool)> {
    let data = unary(raw)?;
    if conversation {
        let result = bytes(data, 3)?.unwrap_or(&[]);
        Ok((number(result, 1)?, number(result, 2)? == Some(1)))
    } else {
        Ok((number(data, 2)?, number(data, 3)? == Some(1)))
    }
}

/// Build a gRPC-Web `UpdateConversationRequest` reading the chats up to `last_message_id`
/// (field 10, Snapchat's read watermark). Snaps below it stay unopened: Snapchat opens Snaps
/// one by one (`UpdateContentMessage` Read), never with the watermark.
pub(crate) fn read_conversation_request(
    self_id: &str,
    conversation_id: &str,
    current_version: i64,
    last_message_id: i64,
    resolution_id: u64,
) -> WireResult<Vec<u8>> {
    if resolution_id == 0 || last_message_id <= 0 {
        return Err("invalid Snapchat read parameters");
    }
    let mut wm = Vec::new();
    put_num(&mut wm, 2, last_message_id as u64);
    let mut read = Vec::new();
    put_id(&mut read, 1, self_id)?;
    put_bytes(&mut read, 2, &wm);
    let mut req = Vec::new();
    put_id(&mut req, 1, conversation_id)?;
    put_num(&mut req, 2, resolution_id);
    if current_version > 0 {
        put_num(&mut req, 3, current_version as u64);
    }
    put_bytes(&mut req, 10, &read);
    packet(req)
}

/// Build a gRPC-Web `UpdateConversationRequest` telling Snapchat the chat was viewed, as Snapchat
/// Web does when a conversation is on screen: `{1: conversation, 2: random, 3: version, 19: {1: self}}`.
/// It carries no message ID and never opens Snaps (they are opened one by one).
pub(crate) fn conversation_viewed_request(
    self_id: &str,
    conversation_id: &str,
    current_version: i64,
    resolution_id: u64,
) -> WireResult<Vec<u8>> {
    if resolution_id == 0 {
        return Err("invalid Snapchat conversation parameters");
    }
    let mut viewer = Vec::new();
    put_id(&mut viewer, 1, self_id)?;
    let mut req = Vec::new();
    put_id(&mut req, 1, conversation_id)?;
    put_num(&mut req, 2, resolution_id);
    if current_version > 0 {
        put_num(&mut req, 3, current_version as u64);
    }
    put_bytes(&mut req, 19, &viewer);
    packet(req)
}

/// The ID of the one-to-one chat of two people: Snapchat's clients derive it (a UUID v5, the
/// greater of the two IDs first), so a chat is opened without asking anything.
pub(crate) fn one_to_one_id(a: &str, b: &str) -> WireResult<String> {
    use sha1::{Digest, Sha1};
    const NAMESPACE: &str = "079426a1-944b-4547-a2e0-445c3ff3cd20";
    let (a, b) = (raw_id(a)?, raw_id(b)?);
    if a == b {
        return Err("a chat with oneself");
    }
    let hash = Sha1::new().chain_update(raw_id(NAMESPACE)?).chain_update(a.max(b)).chain_update(a.min(b)).finalize();
    let mut id: [u8; 16] = hash[..16].try_into().expect("a SHA-1 has 20 bytes");
    id[6] = id[6] & 0x0f | 0x50;
    id[8] = id[8] & 0x3f | 0x80;
    uuid_string(&id).ok_or("invalid chat ID")
}

/// Build a gRPC-Web `CreateConversationRequest` for a group of `others` and oneself, under the
/// new ID `conversation_id`. Its epoch (field 11, see kraken.rs) is left out: that is optional.
pub(crate) fn create_group_request(self_id: &str, others: &[String], title: &str, conversation_id: &str, resolution_id: u64) -> WireResult<Vec<u8>> {
    if resolution_id == 0 || others.len() < 2 {
        return Err("invalid Snapchat group");
    }
    let mut req = Vec::new();
    put_id(&mut req, 1, self_id)?;
    put_num(&mut req, 2, resolution_id);
    for id in others.iter().map(String::as_str).chain([self_id]) {
        put_id(&mut req, 3, id)?;
    }
    if !title.is_empty() {
        put_bytes(&mut req, 4, title.as_bytes());
    }
    put_id(&mut req, 5, conversation_id)?;
    put_num(&mut req, 6, 1); // a group
    packet(req)
}

/// The conversation `CreateConversation` made: `{2: {1: made, 4: its metadata}}`. The ID is the
/// one asked for when the answer gives no other.
pub(crate) fn created_group(raw: &[u8], asked: &str) -> WireResult<Option<String>> {
    let result = bytes(unary(raw)?, 2)?.unwrap_or_default();
    if number(result, 1)? != Some(1) {
        return Ok(None);
    }
    let metadata = bytes(result, 4)?.unwrap_or_default();
    Ok(Some(id_at(metadata, 1)?.unwrap_or_else(|| asked.to_owned())))
}

/// What changes in a group (`UpdateConversation`).
pub(crate) enum GroupChange<'a> {
    Rename { old: &'a str, new: &'a str },
    Add(&'a [String]),
    Leave,
}

pub(crate) fn change_group_request(self_id: &str, conversation_id: &str, current_version: i64, resolution_id: u64, change: &GroupChange) -> WireResult<Vec<u8>> {
    if resolution_id == 0 {
        return Err("invalid Snapchat conversation parameters");
    }
    let mut action = Vec::new();
    put_id(&mut action, 1, self_id)?;
    let tag = match change {
        GroupChange::Rename { old, new } => {
            for (tag, name) in [(2, old), (3, new)] {
                if !name.is_empty() {
                    put_bytes(&mut action, tag, name.as_bytes());
                }
            }
            4
        }
        GroupChange::Add(people) => {
            if people.is_empty() {
                return Err("nobody to add");
            }
            for id in *people {
                put_id(&mut action, 2, id)?;
            }
            for id in *people {
                let mut one = Vec::new();
                put_id(&mut one, 1, id)?;
                put_bytes(&mut action, 3, &one);
            }
            5
        }
        GroupChange::Leave => {
            put_id(&mut action, 2, self_id)?;
            6
        }
    };
    let mut req = Vec::new();
    put_id(&mut req, 1, conversation_id)?;
    put_num(&mut req, 2, resolution_id);
    if current_version > 0 {
        put_num(&mut req, 3, current_version as u64);
    }
    put_bytes(&mut req, tag, &action);
    packet(req)
}

/// Build a gRPC-Web `SendTypingNotificationRequest`.
#[allow(dead_code)]
pub(crate) fn typing_request(self_id: &str, conversation_id: &str, last_message_id: i64) -> WireResult<Vec<u8>> {
    let mut req = Vec::new();
    put_id(&mut req, 1, self_id)?;
    put_id(&mut req, 2, conversation_id)?;
    if last_message_id > 0 {
        put_num(&mut req, 3, last_message_id as u64);
    }
    packet(req)
}

/// Build a gRPC-Web `QueryMessageWindowRequest`: the messages from `newest_id` down
/// (`i64::MAX` for the latest), itself included. Field 1 = conversation, field 2 = the message to
/// go down from, field 3 = direction (1 = backward), field 4 = count. Snapchat leaves out the
/// message field 2 names (Snapchat Web gives the oldest one it has), so the one above is sent.
pub(crate) fn query_window_request(
    conversation_id: &str,
    newest_id: i64,
    count: u32,
) -> WireResult<Vec<u8>> {
    if newest_id <= 0 || count == 0 {
        return Err("invalid Snapchat window parameters");
    }
    let mut req = Vec::new();
    put_id(&mut req, 1, conversation_id)?;
    put_num(&mut req, 2, newest_id.saturating_add(1) as u64);
    put_num(&mut req, 3, 1);
    put_num(&mut req, 4, u64::from(count));
    packet(req)
}

/// The groups' encryption data in the answer to `DeltaSync` or `BatchDeltaSync`: `(group, its
/// metadata's field 36)`.
pub(crate) fn group_epochs(method: Method, raw: &[u8]) -> Vec<([u8; 16], &[u8])> {
    let Ok(data) = unary(raw) else { return Vec::new() };
    let one = |delta| -> Option<([u8; 16], &[u8])> {
        let metadata = bytes(delta, 3).ok()??;
        let group = bytes(bytes(metadata, 1).ok()??, 1).ok()??;
        Some((group.try_into().ok()?, bytes(metadata, 36).ok()??))
    };
    match method {
        Method::DeltaSync => one(data).into_iter().collect(),
        Method::BatchDeltaSync => Fields::new(data)
            .flatten()
            .filter_map(|f| match f {
                (1, Value::Bytes(member)) => one(bytes(member, 1).ok()??),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// The messages of a `QueryMessageWindow` answer as they are: `(ID, envelope, destination, sender)`.
/// One that can't be read is left out.
#[allow(clippy::type_complexity)]
pub(crate) fn window_envelopes(raw: &[u8]) -> WireResult<Vec<(i64, &[u8], &[u8], &[u8])>> {
    let read = |m| -> WireResult<Option<(i64, &[u8], &[u8], &[u8])>> {
        let (Some(id), Some(envelope)) = (number(m, 1)?, bytes(m, 4)?) else { return Ok(None) };
        let sender = bytes(bytes(m, 2)?.unwrap_or_default(), 1)?.unwrap_or_default();
        Ok(Some((id, envelope, bytes(m, 3)?.unwrap_or_default(), sender)))
    };
    Ok(Fields::new(unary(raw)?)
        .flatten()
        .filter_map(|f| match f {
            (1, Value::Bytes(m)) => read(m).ok().flatten(),
            _ => None,
        })
        .collect())
}

/// Snapchat's own reactions (its web client's `ReactionType`, 2026-11-21): the ones its apps
/// draw as Bitmoji. Any other reaction carries its emoji as text.
const INTENTS: [(i64, &str); 14] = [
    (1, "❤️"),
    (2, "😂"),
    (3, "🔥"),
    (4, "👍"),
    (5, "👎"),
    (6, "😢"),
    (7, "😮"),
    (8, "❓"),
    (9, "😘"),
    (10, "😭"),
    (11, "💀"),
    (12, "❗"),
    (13, "😡"),
    (14, "🫡"),
];

/// A reaction's emoji from its content `{1: one of Snapchat's own, 2: any other emoji}`.
/// One of Snapchat's own not known here yet shows as a heart rather than not at all.
pub(crate) fn reaction_emoji(content: &[u8]) -> Option<String> {
    if let Ok(Some(text)) = string(content, 2)
        && !text.is_empty() {
            return Some(text);
        }
    let intent = number(content, 1).ok().flatten().filter(|n| *n > 0)?;
    Some(INTENTS.iter().find(|(n, _)| *n == intent).map_or("❤️", |(_, e)| e).to_string())
}

/// The number of one of Snapchat's own reactions; `None` for an emoji sent as itself.
pub(crate) fn emoji_to_intent(emoji: &str) -> Option<i64> {
    let bare = |e: &str| e.replace('\u{fe0f}', "");
    let wanted = bare(emoji);
    INTENTS.iter().find(|(_, e)| bare(e) == wanted).map(|(n, _)| *n)
}

/// An emoji kept in place, so that an update stays a plain value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct EmojiText {
    bytes: [u8; 64],
    len: u8,
}

impl EmojiText {
    /// `None` when empty or longer than any emoji.
    pub(crate) fn new(emoji: &str) -> Option<Self> {
        let mut bytes = [0u8; 64];
        bytes.get_mut(..emoji.len()).filter(|b| !b.is_empty())?.copy_from_slice(emoji.as_bytes());
        Some(Self { bytes, len: emoji.len() as u8 })
    }

    fn as_str(&self) -> &str {
        str::from_utf8(&self.bytes[..usize::from(self.len)]).unwrap_or_default()
    }
}

/// The update that reacts with `emoji`.
pub(crate) fn react_kind(emoji: &str) -> Option<UpdateKind> {
    match emoji_to_intent(emoji) {
        Some(n) => Some(UpdateKind::React(n)),
        None => EmojiText::new(emoji).map(UpdateKind::ReactEmoji),
    }
}

/// Taking back `emoji`, our reaction until now.
pub(crate) fn unreact_kind(emoji: &str) -> Option<UpdateKind> {
    match react_kind(emoji)? {
        UpdateKind::React(n) => Some(UpdateKind::Unreact(n)),
        UpdateKind::ReactEmoji(e) => Some(UpdateKind::UnreactEmoji(e)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As Snapchat Web sends them: `16: {1: {1: {1: 4}}, 2: 1}`, then `17: {1: {1: 4}}`.
    #[test]
    fn a_reaction_taken_back_says_which_one() {
        let action = |kind| update_parts(&update_message_request(ACCOUNT, ROOM, 3, 55, 9, 0, kind).unwrap()).2;
        assert_eq!(bytes(&action(react_kind("👍").unwrap()), 16).unwrap(), Some(&[0x0a, 4, 0x0a, 2, 8, 4, 0x10, 1][..]));
        assert_eq!(bytes(&action(unreact_kind("👍").unwrap()), 17).unwrap(), Some(&[0x0a, 2, 8, 4][..]));
        assert_eq!(bytes(&action(unreact_kind("🦄").unwrap()), 17).unwrap(), Some(&b"\x0a\x06\x12\x04\xf0\x9f\xa6\x84"[..]));
        assert!(unreact_kind("").is_none());
    }

    #[test]
    fn reactions_are_snapchats_own_or_any_emoji() {
        assert_eq!(reaction_emoji(&[0x08, 8]).as_deref(), Some("❓"));
        assert_eq!(reaction_emoji(&[0x08, 13]).as_deref(), Some("😡"));
        assert_eq!(reaction_emoji(&[0x08, 99]).as_deref(), Some("❤️"));
        let mut other = Vec::new();
        put_bytes(&mut other, 2, "🦄".as_bytes());
        assert_eq!(reaction_emoji(&other).as_deref(), Some("🦄"));
        assert_eq!(reaction_emoji(&[]), None);
        // Sent as Snapchat's own when it has one, with or without its variation selector.
        assert_eq!((emoji_to_intent("😡"), emoji_to_intent("❤"), emoji_to_intent("🦄")), (Some(13), Some(1), None));
        let sent = |emoji| update_message_request(ACCOUNT, ROOM, 1, 5, 9, 0, react_kind(emoji).unwrap()).unwrap();
        let has = |hay: Vec<u8>, needle: &[u8]| hay.windows(needle.len()).any(|w| w == needle);
        assert!(has(sent("😡"), &[0x0a, 2, 0x08, 13]));
        assert!(has(sent("🦄"), &[&[0x0a, 6, 0x12, 4], "🦄".as_bytes()].concat()));
        assert!(react_kind("").is_none() && react_kind(&"a".repeat(65)).is_none());
    }
    const ACCOUNT: &str = "12345678-1111-2222-3333-444444444444";
    const ROOM: &str = "87654321-2222-3333-4444-555555555555";

    fn response(raw: Vec<u8>) -> Vec<u8> {
        let mut rpc = packet(raw).unwrap();
        let mut trailer = packet(b"grpc-status: 0\r\n".to_vec()).unwrap();
        trailer[0] = 0x80;
        rpc.extend(trailer);
        rpc
    }

    fn message(kind: u64, mode: u32, tombstone: bool) -> Vec<u8> {
        let mut enc = Vec::new();
        put_bytes(&mut enc, mode, &[]);
        let mut text = Vec::new();
        put_bytes(&mut text, 1, "Ça marche 👋".as_bytes());
        let mut contents = Vec::new();
        put_bytes(&mut contents, 2, &text);
        let mut envelope = Vec::new();
        put_num(&mut envelope, 2, kind);
        put_bytes(&mut envelope, 3, &enc);
        put_bytes(&mut envelope, 4, &contents);
        let mut conversation = Vec::new();
        put_id(&mut conversation, 1, ROOM).unwrap();
        let mut destination = Vec::new();
        put_bytes(&mut destination, 1, &conversation);
        let mut meta = Vec::new();
        put_num(&mut meta, 1, 1_700_000_000_000);
        if tombstone {
            put_num(&mut meta, 3, 1);
        }
        let mut msg = Vec::new();
        put_num(&mut msg, 1, 487);
        put_id(&mut msg, 2, ACCOUNT).unwrap();
        put_bytes(&mut msg, 3, &destination);
        put_bytes(&mut msg, 4, &envelope);
        put_bytes(&mut msg, 6, &meta);
        msg
    }

    #[test]
    fn plaintext_chat_is_attributed_and_other_content_never_reaches_decoder() {
        let mut delta = Vec::new();
        for m in [
            message(1, 1, false),
            message(0, 1, false),
            message(21, 1, false),
            message(1, 6, false),
            message(1, 1, true),
        ] {
            put_bytes(&mut delta, 4, &m);
        }
        let calls = std::cell::Cell::new(0);
        let rpc = response(delta);
        let page = decode_response_with(Method::DeltaSync, &rpc, |envelope| {
            calls.set(calls.get() + 1);
            unencrypted_chat(envelope)
        })
        .unwrap();
        assert_eq!(calls.get(), 2);
        assert_eq!(page.messages.len(), 1);
        assert_eq!(page.opaque_chats, 1);
        assert_eq!(page.deleted_messages, [(ROOM.to_owned(), 487)]);
        let m = &page.messages[0];
        assert_eq!(
            (
                m.conversation_id.as_str(),
                m.sender_id.as_str(),
                m.id,
                m.created_at_ms,
                &m.body
            ),
            (
                ROOM,
                ACCOUNT,
                487,
                1_700_000_000_000,
                &ChatBody::Text("Ça marche 👋".into())
            )
        );
    }

    #[test]
    fn feed_cursor_group_title_deleted_and_indicator() {
        let mut version = Vec::new();
        put_id(&mut version, 1, ROOM).unwrap();
        put_num(&mut version, 2, 22);
        let mut entry = Vec::new();
        put_bytes(&mut entry, 1, &version);
        put_num(&mut entry, 3, 1_700_000_000_000);
        put_num(&mut entry, 4, 1);
        put_id(&mut entry, 7, ACCOUNT).unwrap();
        put_num(&mut entry, 8, 1);
        put_bytes(&mut entry, 9, b"Test group");
        let mut marker = Vec::new();
        put_num(&mut marker, 1, 400);
        put_id(&mut marker, 2, ROOM).unwrap();
        let mut feed = Vec::new();
        put_bytes(&mut feed, 1, &entry);
        put_bytes(&mut feed, 2, b"next");
        put_num(&mut feed, 3, 1);
        put_num(&mut feed, 5, 1);
        put_bytes(&mut feed, 6, &marker);
        let page = decode_response(Method::SyncConversations, &response(feed)).unwrap();
        let c = &page.conversations[0];
        assert_eq!(
            (c.id.as_str(), c.version, c.title.as_deref(), c.is_group, c.deleted),
            (ROOM, Some(22), Some("Test group"), Some(true), true)
        );
        assert_eq!(c.participants, [ACCOUNT.to_string()]);
        assert!(page.incomplete && page.reset_feed);
        assert_eq!(page.last_conversation, Some((400, ROOM.into())));
        assert_eq!(page.sync_token.as_deref(), Some(b"next".as_slice()));
    }

    /// One feed entry that can't be read (a field of another type than expected) is skipped
    /// alone: before, it failed the whole page, so the chats after it were never listed and
    /// the sync asked the same page again forever.
    #[test]
    fn an_unreadable_feed_entry_is_skipped_alone() {
        let entry = |room: &str, ts: u64| {
            let mut version = Vec::new();
            put_id(&mut version, 1, room).unwrap();
            put_num(&mut version, 2, 1);
            let mut entry = Vec::new();
            put_bytes(&mut entry, 1, &version);
            put_num(&mut entry, 3, ts);
            entry
        };
        let other = "aaaaaaaa-0000-4000-8000-000000000009";
        let mut bad = entry(ACCOUNT, 5);
        put_bytes(&mut bad, 18, b"not a number");
        for method in [Method::SyncConversations, Method::QueryConversations] {
            let mut feed = Vec::new();
            put_bytes(&mut feed, 1, &entry(ROOM, 300));
            put_bytes(&mut feed, 1, &bad);
            put_bytes(&mut feed, 1, &entry(other, 200));
            let page = decode_response(method, &response(feed)).unwrap();
            let ids: Vec<_> = page.conversations.iter().map(|c| c.id.as_str()).collect();
            assert_eq!(ids, [ROOM, other]);
            assert_eq!(page.failed_entries, 1);
            // The oldest chat read, to ask for the older ones from.
            assert_eq!(oldest_entry(&page.conversations), Some((200, other.into())));
        }
        assert_eq!(oldest_entry(&[Conversation { id: ROOM.into(), ..Default::default() }]), None);
    }

    /// The user's own read watermark: FeedEntry field 18 (the chat read on the phone).
    #[test]
    fn feed_entry_carries_our_read_watermark() {
        let mut version = Vec::new();
        put_id(&mut version, 1, ROOM).unwrap();
        put_num(&mut version, 2, 3);
        let mut entry = Vec::new();
        put_bytes(&mut entry, 1, &version);
        put_num(&mut entry, 3, 1_700_000_000_000);
        put_num(&mut entry, 18, 41);
        let mut feed = Vec::new();
        put_bytes(&mut feed, 1, &entry);
        let page = decode_response(Method::SyncConversations, &response(feed)).unwrap();
        assert_eq!(page.conversations[0].my_watermark, Some(41));
        // Zero is no watermark.
        let mut entry = Vec::new();
        put_bytes(&mut entry, 1, &version);
        put_num(&mut entry, 18, 0);
        let mut feed = Vec::new();
        put_bytes(&mut feed, 1, &entry);
        let page = decode_response(Method::SyncConversations, &response(feed)).unwrap();
        assert_eq!(page.conversations[0].my_watermark, None);
    }

    #[test]
    fn one_unreadable_message_or_member_fails_alone() {
        // A message field of the wrong type is skipped; the good one still comes.
        let mut delta = Vec::new();
        put_num(&mut delta, 4, 7);
        put_bytes(&mut delta, 4, &message(1, 1, false));
        let page = decode_response(Method::DeltaSync, &response(delta.clone())).unwrap();
        assert_eq!((page.messages.len(), page.opaque_chats), (1, 1));
        // A batch member whose delta can't be read fails for its chat only.
        let mut meta = Vec::new();
        put_id(&mut meta, 1, ROOM).unwrap();
        let mut version = Vec::new();
        put_id(&mut version, 1, ACCOUNT).unwrap();
        let mut entry = Vec::new();
        put_bytes(&mut entry, 1, &version);
        let mut bad = Vec::new();
        put_bytes(&mut bad, 3, &meta);
        put_bytes(&mut bad, 6, &entry);
        let mut bad_member = Vec::new();
        put_bytes(&mut bad_member, 1, &bad);
        let mut good_member = Vec::new();
        put_bytes(&mut good_member, 1, &delta);
        let mut batch = Vec::new();
        put_bytes(&mut batch, 1, &bad_member);
        put_bytes(&mut batch, 1, &good_member);
        let page = decode_response(Method::BatchDeltaSync, &response(batch)).unwrap();
        assert_eq!(page.batch_members, 2);
        assert_eq!(page.failed_rooms, [(ROOM.into(), true)]);
        assert_eq!(page.messages.len(), 1);
    }

    #[test]
    fn bad_trailer_and_failed_batch_member_never_deliver_a_message() {
        let mut delta = Vec::new();
        put_bytes(&mut delta, 4, &message(1, 1, false));
        let mut member = Vec::new();
        put_bytes(&mut member, 1, &delta);
        let mut failure = Vec::new();
        put_id(&mut failure, 1, ROOM).unwrap();
        put_num(&mut failure, 3, 1);
        put_bytes(&mut member, 2, &failure);
        let mut batch = Vec::new();
        put_bytes(&mut batch, 1, &member);
        let mut rpc = response(batch);
        let page = decode_response(Method::BatchDeltaSync, &rpc).unwrap();
        assert_eq!(page.failed_batch_members, 1);
        assert_eq!(page.failed_rooms, [(ROOM.into(), true)]);
        assert!(page.messages.is_empty());
        let status = rpc.len() - 3;
        rpc[status] = b'8';
        assert!(decode_response(Method::BatchDeltaSync, &rpc).is_err());
        assert!(decode_response(Method::BatchDeltaSync, &rpc[..rpc.len() - 1]).is_err());
    }

    #[test]
    fn existing_cursor_and_versions_are_preserved_by_request_builders() {
        let bootstrap = conversations_request(ACCOUNT, None, &[]).unwrap();
        let data = frame(&mut bootstrap.as_slice()).unwrap().1;
        assert_eq!(bytes(data, 2).unwrap(), Some(b"useV4".as_slice()));
        assert_eq!(id_at(data, 1).unwrap().as_deref(), Some(ACCOUNT));
        let cont = conversations_request(ACCOUNT, Some(b"next"), &[(ROOM, 42)]).unwrap();
        let data = frame(&mut cont.as_slice()).unwrap().1;
        let vi = bytes(data, 3).unwrap().unwrap();
        assert_eq!(bytes(data, 2).unwrap(), Some(b"next".as_slice()));
        assert_eq!(number(vi, 2).unwrap(), Some(42));
        assert_eq!(id_at(vi, 1).unwrap().as_deref(), Some(ROOM));
        let req = batch_delta_request(ACCOUNT, &[(ROOM, None, 0)]).unwrap();
        let item = bytes(frame(&mut req.as_slice()).unwrap().1, 1).unwrap().unwrap();
        assert_eq!(id_at(item, 2).unwrap().as_deref(), Some(ROOM));
        assert_eq!(id_at(item, 4).unwrap().as_deref(), Some(ACCOUNT));
        assert!(bytes(item, 6).unwrap().is_none());
        assert!(conversations_request("invalid", None, &[]).is_err());
        assert!(batch_delta_request(ACCOUNT, &[(ROOM, None, -1)]).is_err());
    }

    #[test]
    fn partial_query_pages_continue_with_a_timestamp_and_id_and_stop_on_no_more() {
        let req = query_request(ACCOUNT, b"cursor", (1_700_000_001_000, ROOM), 25).unwrap();
        let data = frame(&mut req.as_slice()).unwrap().1;
        assert_eq!(number(data, 3).unwrap(), Some(25));
        assert_eq!(bytes(data, 5).unwrap(), Some(b"cursor".as_slice()));
        let marker = bytes(data, 4).unwrap().unwrap();
        assert_eq!(id_at(marker, 2).unwrap().as_deref(), Some(ROOM));
        assert_eq!(number(marker, 1).unwrap(), Some(1_700_000_001_000));
        let mut page_data = Vec::new();
        put_bytes(&mut page_data, 3, b"next");
        put_bytes(&mut page_data, 4, marker);
        let partial = decode_response(Method::QueryConversations, &response(page_data.clone())).unwrap();
        assert!(partial.incomplete);
        assert_eq!(partial.sync_token.as_deref(), Some(b"next".as_slice()));
        assert_eq!(partial.last_conversation, Some((1_700_000_001_000, ROOM.into())));
        put_num(&mut page_data, 2, 1);
        assert!(
            !decode_response(Method::QueryConversations, &response(page_data))
                .unwrap()
                .incomplete
        );
        assert!(query_request(ACCOUNT, b"", (1, ROOM), 1).is_err());
    }

    #[test]
    fn standalone_delta_replays_the_same_requested_room_and_version_as_a_batch_member() {
        let single = delta_request(ACCOUNT, ROOM, Some(ACCOUNT), 30).unwrap();
        let batch = batch_delta_request(ACCOUNT, &[(ROOM, Some(ACCOUNT), 30)]).unwrap();
        let standalone_payload = frame(&mut single.as_slice()).unwrap().1;
        let batch_payload = frame(&mut batch.as_slice()).unwrap().1;
        assert_eq!(bytes(batch_payload, 1).unwrap(), Some(standalone_payload));
        assert_eq!(number(standalone_payload, 1).unwrap(), Some(30));
        assert_eq!(id_at(standalone_payload, 6).unwrap().as_deref(), Some(ACCOUNT));
    }

    /// The action of an `UpdateContentMessage` request, with the outer random and version.
    fn update_parts(req: &[u8]) -> (i64, Option<i64>, Vec<u8>) {
        let data = frame(&mut &req[..]).unwrap().1;
        let action = bytes(data, 3).unwrap().unwrap().to_vec();
        (number(data, 1).unwrap().unwrap(), number(data, 2).unwrap(), action)
    }

    #[test]
    fn opening_and_replaying_a_snap_send_fields_4_and_13_as_snapchat_web() {
        let open = update_message_request(ACCOUNT, ROOM, 41, 9_001, 77, 1_764_700_000_000, UpdateKind::Read).unwrap();
        let (random, version, action) = update_parts(&open);
        assert_eq!((random, version), (77, Some(41)));
        assert_eq!(id_at(&action, 1).unwrap().as_deref(), Some(ACCOUNT));
        assert_eq!(number(&action, 2).unwrap(), Some(9_001));
        assert_eq!(id_at(&action, 3).unwrap().as_deref(), Some(ROOM));
        assert_eq!(bytes(&action, 4).unwrap(), Some(&[][..]));
        assert_eq!(number(&action, 14).unwrap(), Some(1_764_700_000_000));
        for absent in [5, 6, 7, 8, 13, 16, 17] {
            assert!(only(&action, absent).unwrap().is_none(), "field {absent} in an open");
        }

        let replay = update_message_request(ACCOUNT, ROOM, 42, 9_001, 78, 1_764_700_005_000, UpdateKind::Replay).unwrap();
        let (_, version, action) = update_parts(&replay);
        assert_eq!(version, Some(42));
        assert_eq!(bytes(&action, 13).unwrap(), Some(&[][..]));
        assert_eq!(number(&action, 2).unwrap(), Some(9_001));
        for absent in [4, 5, 6, 7, 8] {
            assert!(only(&action, absent).unwrap().is_none(), "field {absent} in a replay");
        }
        // Same request otherwise: only the action field differs.
        let a = update_message_request(ACCOUNT, ROOM, 42, 9_001, 78, 5, UpdateKind::Read).unwrap();
        let b = update_message_request(ACCOUNT, ROOM, 42, 9_001, 78, 5, UpdateKind::Replay).unwrap();
        assert_eq!(a.len(), b.len());
        // No version known yet: field 2 is left out, as Snapchat Web does for a new chat.
        assert_eq!(update_parts(&update_message_request(ACCOUNT, ROOM, 0, 1, 1, 0, UpdateKind::Replay).unwrap()).1, None);
        assert!(update_message_request(ACCOUNT, ROOM, 1, 0, 1, 0, UpdateKind::Replay).is_err());
        assert!(update_message_request(ACCOUNT, ROOM, 1, 1, 0, 0, UpdateKind::Replay).is_err());
    }

    /// Snapchat Web asking from message 1594 was given 1593 and older, though 1594 exists.
    #[test]
    fn a_window_asks_from_the_message_above_since_snapchat_leaves_that_one_out() {
        let from = |newest| {
            let req = query_window_request(ROOM, newest, 50).unwrap();
            let data = frame(&mut req.as_slice()).unwrap().1;
            assert_eq!((number(data, 3).unwrap(), number(data, 4).unwrap()), (Some(1), Some(50)));
            number(data, 2).unwrap()
        };
        assert_eq!(from(1593), Some(1594));
        assert_eq!(from(i64::MAX), Some(i64::MAX));
        assert!(query_window_request(ROOM, 0, 50).is_err());
    }

    #[test]
    fn a_new_chat_or_group_and_its_changes_are_written_as_the_web_client_builds_them() {
        const ME: &str = "aabbccdd-0000-4000-8000-000000000001";
        const ANA: &str = "aabbccdd-0000-4000-8000-000000000002";
        const BOB: &str = "aabbccdd-0000-4000-8000-000000000003";
        // Whoever opens it, the chat of two people has one ID.
        assert_eq!(one_to_one_id(ME, ANA).unwrap(), "6c8882ff-2351-503a-b7b8-fd1ef65bfef7");
        assert_eq!(one_to_one_id(ANA, ME).unwrap(), one_to_one_id(ME, ANA).unwrap());
        assert!(one_to_one_id(ME, ME).is_err());

        let id = |tag, who: &str| {
            let mut out = Vec::new();
            put_id(&mut out, tag, who).unwrap();
            out
        };
        let text = |tag, s: &str| {
            let mut out = Vec::new();
            put_bytes(&mut out, tag, s.as_bytes());
            out
        };
        let num = |tag, n| {
            let mut out = Vec::new();
            put_num(&mut out, tag, n);
            out
        };
        let people = [ANA.to_owned(), BOB.to_owned()];
        let made = create_group_request(ME, &people, "Team", ROOM, 7).unwrap();
        assert_eq!(made[5..], [id(1, ME), num(2, 7), id(3, ANA), id(3, BOB), id(3, ME), text(4, "Team"), id(5, ROOM), num(6, 1)].concat());
        assert!(create_group_request(ME, &people[..1], "", ROOM, 7).is_err());

        let change = |change| {
            let raw = change_group_request(ME, ROOM, 9, 7, &change).unwrap();
            let start = [id(1, ROOM), num(2, 7), num(3, 9)].concat();
            assert_eq!(raw[5..5 + start.len()], start);
            raw[5 + start.len()..].to_vec()
        };
        let action = |tag, parts: &[Vec<u8>]| {
            let mut out = Vec::new();
            put_bytes(&mut out, tag, &parts.concat());
            out
        };
        assert_eq!(change(GroupChange::Rename { old: "Team", new: "Trip" }), action(4, &[id(1, ME), text(2, "Team"), text(3, "Trip")]));
        let one = |who| {
            let mut out = Vec::new();
            put_bytes(&mut out, 3, &id(1, who));
            out
        };
        assert_eq!(change(GroupChange::Add(&people)), action(5, &[id(1, ME), id(2, ANA), id(2, BOB), one(ANA), one(BOB)]));
        assert_eq!(change(GroupChange::Leave), action(6, &[id(1, ME), id(2, ME)]));

        // The answer: the group's own ID when it gives one, and nothing when it wasn't made.
        let answer = |ok: u64, metadata: &[u8]| {
            let mut result = num(1, ok);
            put_bytes(&mut result, 4, metadata);
            let mut body = Vec::new();
            put_bytes(&mut body, 2, &result);
            let mut raw = packet(body).unwrap();
            raw.extend_from_slice(b"\x80\0\0\0\x10grpc-status: 0\r\n");
            raw
        };
        assert_eq!(created_group(&answer(1, &id(1, ANA)), ROOM).unwrap().as_deref(), Some(ANA));
        assert_eq!(created_group(&answer(1, &[]), ROOM).unwrap().as_deref(), Some(ROOM));
        assert_eq!(created_group(&answer(0, &id(1, ANA)), ROOM).unwrap(), None);
    }

    #[test]
    fn save_and_unsave_requests_and_the_write_answer() {
        // The encryption the message is kept under goes with the save, never a guess.
        let save = save_message_request(ACCOUNT, ROOM, 3, 55, 9, 0, b"\x32\x04mode").unwrap();
        let action = update_parts(&save).2;
        let inner = bytes(&action, 6).unwrap().unwrap();
        assert_eq!(bytes(inner, 1).unwrap(), Some(&b"\x32\x04mode"[..]));
        assert!(only(&action, 14).unwrap().is_none());
        // In clear: `6: {}`.
        let save = save_message_request(ACCOUNT, ROOM, 3, 55, 9, 0, &[]).unwrap();
        assert_eq!(bytes(&update_parts(&save).2, 6).unwrap(), Some(&[][..]));
        assert!(update_message_request(ACCOUNT, ROOM, 3, 55, 9, 0, UpdateKind::Save).is_err());
        let unsave = update_message_request(ACCOUNT, ROOM, 3, 55, 9, 0, UpdateKind::Unsave).unwrap();
        let action = update_parts(&unsave).2;
        assert_eq!(bytes(&action, 7).unwrap(), Some(&[][..]));
        assert!(only(&action, 6).unwrap().is_none());

        // `{1: random, 2: new version, 3: 1, 6: {1: server time}}` is a success; 3 != 1 is not.
        let mut ok = Vec::new();
        put_num(&mut ok, 1, 9);
        put_num(&mut ok, 2, 44);
        put_num(&mut ok, 3, 1);
        let mut time = Vec::new();
        put_num(&mut time, 1, 1_764_700_000_000);
        put_bytes(&mut ok, 6, &time);
        assert_eq!(write_result(&response(ok), false).unwrap(), (Some(44), true));
        let mut refused = Vec::new();
        put_num(&mut refused, 2, 45);
        put_num(&mut refused, 3, 2);
        assert_eq!(write_result(&response(refused), false).unwrap(), (Some(45), false));
        assert_eq!(UpdateKind::Replay.label(), "replay");
    }
}
