//! Lightspeed answers: the "step" program and the stored procedures it calls.
//!
//! messenger.com never receives rows: every answer (from the page's preloaded requests and from
//! `gateway.messenger.com/ws/lightspeed`) is a small program, `{"name":null,"step":[…]}`, that
//! the web client runs against its local tables. The program is nested JSON arrays whose first
//! element is an opcode:
//!
//! | op | form | meaning |
//! |----|------|---------|
//! | 1  | `[1, s…]` | run each step in order |
//! | 2  | `[2, n]` | read variable n |
//! | 3  | `[3, n, e]` | variable n = e |
//! | 4  | `[4, first, count, call]` | run a call, its results go to variables first.. |
//! | 5  | `[5, "procName", args…]` | call a stored procedure |
//! | 9  | `[9]` | null (undefined) |
//! | 16 | `[16, "s"]` | a blob given as a string |
//! | 19 | `[19, "123"]` | an int64, as a string |
//! | 20 | `[20, e]` | a value converted for storage (kept as is here) |
//! | 23 | `[23, cond, then, else?]` | if |
//! | 50 | `[50]` | a new array; 51 `[51, arr, v]` appends v to it |
//! | 53 | `[53]` | a new map; 55 `[55, map, "key", v]` sets a key |
//!
//! [`decode`] runs the program without any table: calls are recorded in order with their
//! arguments evaluated, results of calls are taken as `true` (the only use seen is
//! `executeFirstBlockForSyncTransactionV4`, whose result guards the rest of the transaction).
//!
//! The argument positions of the procedures used here come from messenger.com's own JS: each
//! procedure is a module (`LSUpdateOrInsertThread`, `LSInsertMessage`…) that stores its
//! arguments by name (`threadKey: e[7]`), checked against captured values.

use std::collections::BTreeMap;

use serde_json::Value as Json;

/// A value of the Lightspeed program.
#[derive(Clone, Debug, PartialEq)]
pub enum LsValue {
    Null,
    Bool(bool),
    I64(i64),
    F64(f64),
    Str(String),
    Array(Vec<LsValue>),
    Map(BTreeMap<String, LsValue>),
}

impl LsValue {
    pub fn is_null(&self) -> bool {
        matches!(self, LsValue::Null)
    }
    /// An int64, also when given as a plain number or a numeric string.
    pub fn i64(&self) -> Option<i64> {
        match self {
            LsValue::I64(n) => Some(*n),
            LsValue::F64(f) if f.fract() == 0.0 => Some(*f as i64),
            LsValue::Str(s) => s.parse().ok(),
            LsValue::Bool(b) => Some(*b as i64),
            _ => None,
        }
    }
    pub fn str(&self) -> Option<&str> {
        match self {
            LsValue::Str(s) => Some(s),
            _ => None,
        }
    }
    pub fn bool(&self) -> Option<bool> {
        match self {
            LsValue::Bool(b) => Some(*b),
            LsValue::I64(n) => Some(*n != 0),
            _ => None,
        }
    }
    fn truthy(&self) -> bool {
        match self {
            LsValue::Null => false,
            LsValue::Bool(b) => *b,
            LsValue::I64(n) => *n != 0,
            _ => true,
        }
    }
}

/// One stored-procedure call of an answer.
#[derive(Clone, Debug, PartialEq)]
pub struct Call {
    pub name: String,
    pub args: Vec<LsValue>,
}

impl Call {
    pub fn arg(&self, i: usize) -> &LsValue {
        self.args.get(i).unwrap_or(&LsValue::Null)
    }
    pub fn i64(&self, i: usize) -> Option<i64> {
        self.arg(i).i64()
    }
    pub fn i64_or0(&self, i: usize) -> i64 {
        self.i64(i).unwrap_or(0)
    }
    /// A string argument; empty and null both give None.
    pub fn string(&self, i: usize) -> Option<String> {
        self.arg(i).str().filter(|s| !s.is_empty()).map(str::to_string)
    }
    pub fn bool(&self, i: usize) -> bool {
        self.arg(i).bool().unwrap_or(false)
    }
    /// An ID given either as a string or as an int64.
    pub fn id_string(&self, i: usize) -> Option<String> {
        match self.arg(i) {
            LsValue::I64(n) => Some(n.to_string()),
            v => v.str().filter(|s| !s.is_empty()).map(str::to_string),
        }
    }
}

/// Error of a program that can't be run (malformed answer).
#[derive(Debug, Clone, PartialEq)]
pub struct StepError(pub String);

impl std::fmt::Display for StepError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "lightspeed step: {}", self.0)
    }
}

const MAX_DEPTH: usize = 200;

struct Vm {
    vars: Vec<LsValue>,
    calls: Vec<Call>,
    unknown: Vec<i64>,
}

impl Vm {
    fn var(&mut self, n: usize) -> &mut LsValue {
        if n >= self.vars.len() {
            self.vars.resize(n + 1, LsValue::Null);
        }
        &mut self.vars[n]
    }

    fn index(v: &Json) -> Result<usize, StepError> {
        v.as_u64().filter(|n| *n < 100_000).map(|n| n as usize).ok_or_else(|| StepError(format!("bad variable index {v}")))
    }

    /// Evaluates an expression.
    fn eval(&mut self, e: &Json, depth: usize) -> Result<LsValue, StepError> {
        if depth > MAX_DEPTH {
            return Err(StepError("too deep".into()));
        }
        Ok(match e {
            Json::Null => LsValue::Null,
            Json::Bool(b) => LsValue::Bool(*b),
            Json::Number(n) => n.as_i64().map(LsValue::I64).unwrap_or_else(|| LsValue::F64(n.as_f64().unwrap_or(0.0))),
            Json::String(s) => LsValue::Str(s.clone()),
            Json::Object(_) => LsValue::Null,
            Json::Array(a) => {
                let Some(op) = a.first().and_then(Json::as_i64) else {
                    return Err(StepError("expression without an opcode".into()));
                };
                match op {
                    2 => {
                        let n = Self::index(a.get(1).unwrap_or(&Json::Null))?;
                        self.var(n).clone()
                    }
                    9 => LsValue::Null,
                    16 => a.get(1).and_then(Json::as_str).map(|s| LsValue::Str(s.to_string())).unwrap_or(LsValue::Null),
                    19 => match a.get(1) {
                        Some(Json::String(s)) => LsValue::I64(s.parse().map_err(|_| StepError("bad int64".into()))?),
                        Some(Json::Number(n)) => LsValue::I64(n.as_i64().unwrap_or(0)),
                        _ => return Err(StepError("bad int64".into())),
                    },
                    20 => self.eval(a.get(1).unwrap_or(&Json::Null), depth + 1)?,
                    50 => LsValue::Array(Vec::new()),
                    53 => LsValue::Map(BTreeMap::new()),
                    51 => {
                        // [51, [2, n], v]: appends to variable n and gives the array.
                        let v = self.eval(a.get(2).unwrap_or(&Json::Null), depth + 1)?;
                        match a.get(1).and_then(Json::as_array) {
                            Some(r) if r.first().and_then(Json::as_i64) == Some(2) => {
                                let n = Self::index(r.get(1).unwrap_or(&Json::Null))?;
                                let slot = self.var(n);
                                if !matches!(slot, LsValue::Array(_)) {
                                    *slot = LsValue::Array(Vec::new());
                                }
                                if let LsValue::Array(list) = slot {
                                    list.push(v);
                                }
                                slot.clone()
                            }
                            _ => {
                                let mut base = self.eval(a.get(1).unwrap_or(&Json::Null), depth + 1)?;
                                if let LsValue::Array(list) = &mut base {
                                    list.push(v);
                                }
                                base
                            }
                        }
                    }
                    5 => {
                        self.call(a, depth)?;
                        LsValue::Bool(true)
                    }
                    _ => {
                        self.unknown.push(op);
                        LsValue::Null
                    }
                }
            }
        })
    }

    fn call(&mut self, a: &[Json], depth: usize) -> Result<(), StepError> {
        let name = a.get(1).and_then(Json::as_str).ok_or_else(|| StepError("call without a name".into()))?.to_string();
        let mut args = Vec::with_capacity(a.len().saturating_sub(2));
        for x in &a[2.min(a.len())..] {
            args.push(self.eval(x, depth + 1)?);
        }
        self.calls.push(Call { name, args });
        Ok(())
    }

    /// Runs a statement.
    fn exec(&mut self, s: &Json, depth: usize) -> Result<(), StepError> {
        if depth > MAX_DEPTH {
            return Err(StepError("too deep".into()));
        }
        let Some(a) = s.as_array() else { return Ok(()) };
        let Some(op) = a.first().and_then(Json::as_i64) else {
            // A bare list of statements.
            for x in a {
                self.exec(x, depth + 1)?;
            }
            return Ok(());
        };
        match op {
            1 => {
                for x in &a[1..] {
                    self.exec(x, depth + 1)?;
                }
            }
            3 => {
                let n = Self::index(a.get(1).unwrap_or(&Json::Null))?;
                let v = self.eval(a.get(2).unwrap_or(&Json::Null), depth + 1)?;
                *self.var(n) = v;
            }
            4 => {
                let first = Self::index(a.get(1).unwrap_or(&Json::Null))?;
                let count = Self::index(a.get(2).unwrap_or(&Json::Null))?.min(64);
                if let Some(c) = a.get(3).and_then(Json::as_array) {
                    self.call(c, depth + 1)?;
                }
                for i in 0..count {
                    *self.var(first + i) = LsValue::Bool(true);
                }
            }
            5 => self.call(a, depth)?,
            23 => {
                let cond = self.eval(a.get(1).unwrap_or(&Json::Null), depth + 1)?;
                if cond.truthy() {
                    if let Some(t) = a.get(2) {
                        self.exec(t, depth + 1)?;
                    }
                } else if let Some(e) = a.get(3) {
                    self.exec(e, depth + 1)?;
                }
            }
            55 => {
                // [55, [2, n], "key", v]
                let v = self.eval(a.get(3).unwrap_or(&Json::Null), depth + 1)?;
                let key = a.get(2).and_then(Json::as_str).unwrap_or_default().to_string();
                if let Some(r) = a.get(1).and_then(Json::as_array)
                    && r.first().and_then(Json::as_i64) == Some(2)
                {
                    let n = Self::index(r.get(1).unwrap_or(&Json::Null))?;
                    let slot = self.var(n);
                    if !matches!(slot, LsValue::Map(_)) {
                        *slot = LsValue::Map(BTreeMap::new());
                    }
                    if let LsValue::Map(m) = slot {
                        m.insert(key, v);
                    }
                }
            }
            _ => {
                // An expression used as a statement.
                self.eval(s, depth + 1)?;
            }
        }
        Ok(())
    }
}

/// The calls of a step program, in order.
pub fn decode(step: &Json) -> Result<Vec<Call>, StepError> {
    let mut vm = Vm { vars: Vec::new(), calls: Vec::new(), unknown: Vec::new() };
    vm.exec(step, 0)?;
    if !vm.unknown.is_empty() {
        log::debug!("lightspeed step: unknown opcodes {:?}", vm.unknown);
    }
    Ok(vm.calls)
}

/// The calls of an answer's payload, `{"name":…,"step":[…]}` (as an object or a JSON string).
pub fn decode_payload(payload: &Json) -> Result<Vec<Call>, StepError> {
    let owned;
    let p = match payload {
        Json::String(s) => {
            owned = serde_json::from_str::<Json>(s).map_err(|e| StepError(format!("payload: {e}")))?;
            &owned
        }
        other => other,
    };
    match p.get("step") {
        Some(step) => decode(step),
        None => Ok(Vec::new()),
    }
}

// ---------------------------------------------------------------------------------------------
// The procedures that matter, typed.

/// A chat, from `updateOrInsertThread` / `deleteThenInsertThread`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Thread {
    pub thread_key: i64,
    /// 1 one-to-one, 2 group, 15 encrypted one-to-one, 16 encrypted group (others: pages,
    /// communities…).
    pub thread_type: i64,
    pub name: Option<String>,
    pub picture_url: Option<String>,
    pub last_activity_ms: i64,
    pub last_read_watermark_ms: i64,
    pub snippet: Option<String>,
    pub snippet_sender: Option<i64>,
    pub folder: Option<String>,
    /// None: not in this row (a partial update).
    pub mute_until_ms: Option<i64>,
    pub parent_thread_key: Option<i64>,
    pub capabilities: i64,
    pub sync_group: Option<i64>,
}

impl Thread {
    /// Encrypted chats (their messages come from the encrypted half, not from here).
    pub fn is_e2ee(&self) -> bool {
        matches!(self.thread_type, 15 | 16)
    }
    pub fn is_group(&self) -> bool {
        matches!(self.thread_type, 2 | 5 | 16 | 150 | 152 | 154 | 202 | 205 | 206 | 229)
    }
    pub fn unread(&self) -> bool {
        self.last_activity_ms > self.last_read_watermark_ms
    }
    /// Whether the thread's folder says it is archived (Some(false): in the inbox; None: a
    /// folder that says neither, or none given).
    pub fn archived(&self) -> Option<bool> {
        match self.folder.as_deref()? {
            "archived" | "e2ee_cutover_archived" => Some(true),
            "inbox" | "e2ee_cutover" => Some(false),
            _ => None,
        }
    }
}

/// A person, from `verifyContactRowExists` / `deleteThenInsertContact`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Contact {
    pub id: i64,
    pub name: Option<String>,
    pub first_name: Option<String>,
    pub username: Option<String>,
    pub picture_url: Option<String>,
    /// From `deleteThenInsertContact` (complete row) rather than `verifyContactRowExists`.
    pub complete: bool,
}

/// A member of a chat, from `addParticipantIdToGroupThread`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Participant {
    pub thread_key: i64,
    pub contact_id: i64,
    pub read_watermark_ms: i64,
    pub delivered_watermark_ms: i64,
    pub nickname: Option<String>,
    pub is_admin: bool,
}

/// A message of a non-encrypted chat, from `insertMessage` / `upsertMessage`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Message {
    pub thread_key: i64,
    pub message_id: String,
    pub offline_threading_id: Option<String>,
    pub sender_id: i64,
    pub timestamp_ms: i64,
    pub text: Option<String>,
    pub is_admin_message: bool,
    pub is_unsent: bool,
    pub reply_to_message_id: Option<String>,
    pub sticker_id: Option<i64>,
    pub edit_count: i64,
    /// The people (or the whole chat) named in the text, by where they are in it.
    pub mentions: Vec<Mention>,
    /// Its photos, videos, files… (`insert*Attachment`, joined by message ID in `State`).
    pub attachments: Vec<Attachment>,
}

/// A mention in a message's text: who, and where (in UTF-16 code units, as Messenger counts).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Mention {
    /// The person's fbid ("p"), or the chat's thread key for "@everyone" ("t").
    pub id: i64,
    pub offset: usize,
    pub length: usize,
    /// "p" a person, "s" silent, "t" / "a" the whole chat, others rarer.
    pub kind: String,
}

/// The mentions of a message from its four comma-separated lists (ids, offsets, lengths,
/// types); none when the lists don't line up. Sorted by offset.
pub fn parse_mentions(ids: Option<&str>, offsets: Option<&str>, lengths: Option<&str>, types: Option<&str>) -> Vec<Mention> {
    let split = |s: Option<&str>| -> Vec<String> { s.filter(|s| !s.is_empty()).map(|s| s.split(',').map(|x| x.trim().to_string()).collect()).unwrap_or_default() };
    let (ids, offsets, lengths, types) = (split(ids), split(offsets), split(lengths), split(types));
    if ids.is_empty() || ids.len() != offsets.len() || ids.len() != lengths.len() || ids.len() != types.len() {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(ids.len());
    for i in 0..ids.len() {
        let (Ok(id), Ok(offset), Ok(length)) = (ids[i].parse(), offsets[i].parse(), lengths[i].parse()) else { return Vec::new() };
        out.push(Mention { id, offset, length, kind: types[i].clone() });
    }
    out.sort_by_key(|m| m.offset);
    out
}

/// The mentions as Messenger's send task takes them (`mention_data`).
pub fn mention_data(mentions: &[Mention]) -> Json {
    let join = |f: &dyn Fn(&Mention) -> String| mentions.iter().map(f).collect::<Vec<_>>().join(",");
    serde_json::json!({
        "mention_ids": join(&|m| m.id.to_string()),
        "mention_offsets": join(&|m| m.offset.to_string()),
        "mention_lengths": join(&|m| m.length.to_string()),
        "mention_types": join(&|m| m.kind.clone()),
    })
}

/// The procedures of a sync transaction that only say where the stream is.
const SYNC_BOOKKEEPING: &[&str] = &[
    "executeFirstBlockForSyncTransaction",
    "executeFirstBlockForSyncTransactionV4",
    "executeFinallyBlockForSyncTransaction",
    "upsertSequenceId",
    "disableSyncForSyncGroup",
];

/// A sync transaction's first block: its database, the cursor it starts from and the next one.
pub fn first_blocks(calls: &[Call]) -> Vec<(i64, Option<String>, Option<String>)> {
    calls
        .iter()
        .filter(|c| c.name.starts_with("executeFirstBlockForSyncTransaction"))
        .filter_map(|c| Some((c.i64(0)?, c.string(2), c.string(3))))
        .collect()
}

/// `syncStatus` of a sync transaction's first block when the server wants the database synced
/// again from the block's next cursor (a "sync reset" on a live connection).
pub const SYNC_STATUS_RESYNC: i64 = 3;

/// The databases the web client follows to their end: when a sync answer's next cursor moved
/// on, it asks again from there until it stops moving (mailbox, contacts, encrypted chats).
pub const CATCH_UP_DATABASES: &[i64] = &[1, 2, 95];

/// A sync transaction's first block (`executeFirstBlockForSyncTransactionV4`): database 0,
/// epoch 1, current cursor 2, next cursor 3, sequence ID 4, sync status 5, send sync params 6.
#[derive(Clone, Debug, PartialEq)]
pub struct SyncBlock {
    pub database: i64,
    pub current: Option<String>,
    pub next: Option<String>,
    pub status: i64,
    pub send_sync_params: bool,
}

impl SyncBlock {
    /// The cursor to ask from again when this answer to a request sent from `sent` leaves
    /// more to take: its next cursor, when it is a real one that moved on from both the
    /// block's own and the one sent.
    pub fn more_after(&self, sent: Option<&str>) -> Option<&str> {
        let next = self.next.as_deref().filter(|n| !n.is_empty() && *n != "dummy_cursor")?;
        (Some(next) != self.current.as_deref() && Some(next) != sent).then_some(next)
    }

    /// The server asks for this database to be synced again (from `next`).
    pub fn is_reset(&self) -> bool {
        self.status == SYNC_STATUS_RESYNC
    }
}

/// Every sync transaction's first block of an answer.
pub fn sync_blocks(calls: &[Call]) -> Vec<SyncBlock> {
    calls
        .iter()
        .filter(|c| c.name.starts_with("executeFirstBlockForSyncTransaction"))
        .filter_map(|c| Some(SyncBlock { database: c.i64(0)?, current: c.string(2), next: c.string(3), status: c.i64_or0(5), send_sync_params: c.bool(6) }))
        .collect()
}

/// A mailbox transaction that only bumps the sequence ID (`upsertSequenceId`) and carries no
/// rows: what the socket sends for a new message when Meta's "open write" experiment keeps the
/// message itself off the web stream. Gives the cursor the transaction starts from.
pub fn sequence_bump(calls: &[Call]) -> Option<Option<String>> {
    let blocks = first_blocks(calls);
    if blocks.len() != 1 || blocks[0].0 != 1 || !calls.iter().any(|c| c.name == "upsertSequenceId") {
        return None;
    }
    calls.iter().all(|c| SYNC_BOOKKEEPING.contains(&c.name.as_str())).then(|| blocks[0].1.clone())
}

/// What an attachment is (`attachmentType`; 7 = a card with a link, "XMA").
pub mod kind {
    pub const STICKER: i64 = 1;
    pub const IMAGE: i64 = 2;
    pub const ANIMATED_IMAGE: i64 = 3;
    pub const VIDEO: i64 = 4;
    pub const AUDIO: i64 = 5;
    pub const FILE: i64 = 6;
    pub const XMA: i64 = 7;
    pub const EPHEMERAL_IMAGE: i64 = 8;
    pub const EPHEMERAL_VIDEO: i64 = 9;
}

/// A photo, video, voice message, file, sticker or link card of a message, from
/// `insertAttachment` / `insertBlobAttachment` / `insertStickerAttachment` /
/// `insertXmaAttachment` (each keeps its fields at its own positions).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Attachment {
    pub thread_key: i64,
    pub message_id: String,
    /// The attachment's own ID (`attachmentFbid`).
    pub fbid: String,
    pub kind: i64,
    pub filename: Option<String>,
    pub filesize: i64,
    /// The file itself (videos, voice, files, full-size pictures).
    pub playable_url: Option<String>,
    pub playable_mime: Option<String>,
    /// A picture of it (photos, video thumbnails, stickers).
    pub preview_url: Option<String>,
    pub preview_mime: Option<String>,
    pub width: i64,
    pub height: i64,
    pub duration_ms: i64,
    /// Order among the message's attachments.
    pub index: i64,
    /// Link cards: title, subtitle, link.
    pub title: Option<String>,
    pub subtitle: Option<String>,
    pub action_url: Option<String>,
    /// A list card's heading (`listItemsDescriptionText`): a poll's question.
    pub list_description: Option<String>,
    /// When the links stop working (ms; 0: not said).
    pub expires_ms: i64,
}

/// What an answer asks of the local state, for the procedures used here.
#[derive(Clone, Debug, PartialEq)]
pub enum Proc {
    Thread(Thread),
    DeleteThread { thread_key: i64 },
    ThreadName { thread_key: i64, name: Option<String> },
    ThreadSnippet { thread_key: i64, snippet: Option<String>, sender: Option<i64> },
    /// The thread was read up to here (by us, elsewhere).
    ThreadRead { thread_key: i64, watermark_ms: i64 },
    Contact(Contact),
    Participant(Participant),
    RemoveParticipant { thread_key: i64, contact_id: i64 },
    /// Someone read the chat up to `watermark_ms`.
    ReadReceipt { thread_key: i64, contact_id: i64, watermark_ms: i64 },
    Message(Message),
    DeleteMessage { thread_key: i64, message_id: String },
    EditMessage { message_id: String, text: Option<String>, edit_count: i64 },
    Reaction { thread_key: i64, message_id: String, actor_id: i64, reaction: Option<String>, timestamp_ms: i64 },
    RemoveReaction { thread_key: i64, message_id: String, actor_id: i64 },
    /// Not seen live yet: argument positions are the ones of the old MQTT protocol.
    Typing { thread_key: i64, sender_id: i64, typing: bool },
    Attachment(Attachment),
    /// A poll of a chat (`addPollForThread`): the message that made or changed it last.
    Poll { poll_id: i64, thread_key: i64, message_id: Option<String>, timestamp_ms: i64, event_type: i64 },
    /// One of a poll's answers (`addPollOption` / `addPollOptionV2`).
    PollOption { poll_id: i64, option_id: i64, text: String, sort_key: i64, thread_key: Option<i64> },
    /// Someone chose (or took back) an answer (`addPollVote(V2)` / `removePollVote(V2)`).
    PollVote { poll_id: i64, option_id: i64, contact_id: i64, timestamp_ms: i64, add: bool, thread_key: Option<i64> },
    /// The chat's picture changed (`setThreadImageURL`).
    ThreadImage { thread_key: i64, url: Option<String> },
    /// The chat is (`deleteThenInsertMessageRequest`) or isn't anymore (`deleteMessageRequest`)
    /// a message request.
    MessageRequest { thread_key: i64, pending: bool },
    /// The chat went to the archived folder (`moveThreadToArchivedFolder`), or back to the
    /// inbox (`moveThreadToInboxAndUpdateParent`), on another device or by a new message.
    Archived { thread_key: i64, archived: bool },
    /// A sync transaction begins: database, the cursor to resume from next time.
    SyncCursor { database: i64, cursor: Option<String> },
    /// A task answered (its id); tasks are retried until removed.
    TaskDone { task_id: i64 },
    /// A page of a chat's messages was given (`insertNewMessageRange`: thread 0, oldest
    /// message's time 5, whether older ones exist 7), or a page asked for brought nothing
    /// new (`updateExistingMessageRange`: thread 0, time 1; `has_more_before` None).
    MessageRange { thread_key: i64, min_timestamp_ms: i64, has_more_before: Option<bool> },
}

impl Proc {
    /// The chat a procedure is about, for the ones that name one.
    pub fn thread_key(&self) -> Option<i64> {
        match self {
            Proc::Thread(t) => Some(t.thread_key),
            Proc::Participant(p) => Some(p.thread_key),
            Proc::Message(m) => Some(m.thread_key),
            Proc::Attachment(a) => Some(a.thread_key),
            Proc::DeleteThread { thread_key }
            | Proc::ThreadName { thread_key, .. }
            | Proc::ThreadSnippet { thread_key, .. }
            | Proc::ThreadRead { thread_key, .. }
            | Proc::RemoveParticipant { thread_key, .. }
            | Proc::ReadReceipt { thread_key, .. }
            | Proc::DeleteMessage { thread_key, .. }
            | Proc::Reaction { thread_key, .. }
            | Proc::RemoveReaction { thread_key, .. }
            | Proc::Typing { thread_key, .. }
            | Proc::Poll { thread_key, .. }
            | Proc::ThreadImage { thread_key, .. }
            | Proc::MessageRequest { thread_key, .. }
            | Proc::Archived { thread_key, .. }
            | Proc::MessageRange { thread_key, .. } => Some(*thread_key),
            Proc::PollOption { thread_key, .. } | Proc::PollVote { thread_key, .. } => *thread_key,
            Proc::Contact(_) | Proc::EditMessage { .. } | Proc::SyncCursor { .. } | Proc::TaskDone { .. } => None,
        }
    }
}

/// The typed form of a call, when it is one of the procedures used here.
pub fn typed(c: &Call) -> Option<Proc> {
    Some(match c.name.as_str() {
        // threadKey 7, threadType 9 (`LSUpdateOrInsertThread`).
        "updateOrInsertThread" => Proc::Thread(Thread {
            last_activity_ms: c.i64_or0(0),
            last_read_watermark_ms: c.i64_or0(1),
            snippet: c.string(2),
            name: c.string(3),
            picture_url: c.string(4),
            thread_key: c.i64(7)?,
            thread_type: c.i64_or0(9),
            folder: c.string(10),
            mute_until_ms: c.i64(14),
            snippet_sender: c.i64(21).filter(|v| *v != 0),
            parent_thread_key: c.i64(39).filter(|v| *v != 0),
            capabilities: c.i64_or0(53),
            sync_group: c.i64(83),
        }),
        // Same first fields, shifted from 15 on (`LSDeleteThenInsertThread`).
        "deleteThenInsertThread" => Proc::Thread(Thread {
            last_activity_ms: c.i64_or0(0),
            last_read_watermark_ms: c.i64_or0(1),
            snippet: c.string(2),
            name: c.string(3),
            picture_url: c.string(4),
            thread_key: c.i64(7)?,
            thread_type: c.i64_or0(9),
            folder: c.string(10),
            // The whole row: not said is not muted.
            mute_until_ms: Some(c.i64_or0(14)),
            snippet_sender: c.i64(18).filter(|v| *v != 0),
            parent_thread_key: c.i64(35).filter(|v| *v != 0),
            capabilities: c.i64_or0(49),
            sync_group: None,
        }),
        "deleteThread" => Proc::DeleteThread { thread_key: c.i64(0)? },
        "syncUpdateThreadName" => Proc::ThreadName { thread_key: c.i64(1)?, name: c.string(0) },
        // snippet 1, sender 3 (`LSUpdateThreadSnippet`); arg 0 is the thread.
        "updateThreadSnippet" => Proc::ThreadSnippet { thread_key: c.i64(0)?, snippet: c.string(1), sender: c.i64(3).filter(|v| *v != 0) },
        "markThreadRead" => Proc::ThreadRead { thread_key: c.i64(1)?, watermark_ms: c.i64_or0(0) },
        // The newer form: thread first, then the watermark (read on another device).
        "markThreadReadV2" => Proc::ThreadRead { thread_key: c.i64(0)?, watermark_ms: c.i64_or0(1) },
        // id 0, profilePictureUrl 2, name 3, contactType 4, … firstName 21 (`LSVerifyContactRowExists`).
        "verifyContactRowExists" => Proc::Contact(Contact {
            id: c.i64(0)?,
            picture_url: c.string(2),
            name: c.string(3),
            first_name: c.string(21),
            username: None,
            complete: false,
        }),
        // id 0, profilePictureUrl 2, name 9, firstName 18, username 43 (`LSDeleteThenInsertContact`).
        "deleteThenInsertContact" => Proc::Contact(Contact {
            id: c.i64(0)?,
            picture_url: c.string(2),
            name: c.string(9),
            first_name: c.string(18),
            username: c.string(43),
            complete: true,
        }),
        "addParticipantIdToGroupThread" => Proc::Participant(Participant {
            thread_key: c.i64(0)?,
            contact_id: c.i64(1)?,
            read_watermark_ms: c.i64_or0(2),
            delivered_watermark_ms: c.i64_or0(4),
            nickname: c.string(5),
            is_admin: c.bool(6),
        }),
        "removeParticipantFromThread" => Proc::RemoveParticipant { thread_key: c.i64(0)?, contact_id: c.i64(1)? },
        // readWatermark 0, threadKey 1, contactId 2 (`LSUpdateReadReceipt`).
        "updateReadReceipt" => Proc::ReadReceipt { watermark_ms: c.i64_or0(0), thread_key: c.i64(1)?, contact_id: c.i64(2)? },
        // text 0, threadKey 3, timestampMs 5, messageId 8, otid 9, senderId 10, stickerId 11,
        // isAdminMessage 12, isUnsent 17, replySourceId 23, editCount 68 (`LSInsertMessage`;
        // `LSUpsertMessage` has the same positions up to 69).
        "insertMessage" | "upsertMessage" => Proc::Message(Message {
            text: c.string(0),
            thread_key: c.i64(3)?,
            timestamp_ms: c.i64_or0(5),
            message_id: c.string(8)?,
            offline_threading_id: c.string(9),
            sender_id: c.i64_or0(10),
            sticker_id: c.i64(11).filter(|v| *v != 0),
            is_admin_message: c.bool(12),
            is_unsent: c.bool(17),
            reply_to_message_id: c.string(23),
            edit_count: c.i64_or0(68),
            // mentionOffsets 19, mentionLengths 20, mentionIds 21, mentionTypes 22.
            mentions: parse_mentions(c.id_string(21).as_deref(), c.id_string(19).as_deref(), c.id_string(20).as_deref(), c.id_string(22).as_deref()),
            attachments: Vec::new(),
        }),
        // threadKey 32, messageId 37, attachmentFbid 39, attachmentType 34; filename 1,
        // filesize 2, playableUrl 5 (expires 7, mime 8), previewUrl 10 (expires 12, mime 13),
        // previewWidth 16, previewHeight 17, playableDurationMs 25, attachmentIndex 26,
        // actionUrl 65, titleText 66, subtitleText 67 (`LSInsertAttachment`).
        "insertAttachment" => Proc::Attachment(Attachment {
            thread_key: c.i64(32)?,
            message_id: c.string(37)?,
            fbid: c.id_string(39).unwrap_or_default(),
            kind: c.i64_or0(34),
            filename: c.string(1),
            filesize: c.i64_or0(2),
            playable_url: c.string(5),
            playable_mime: c.string(8),
            preview_url: c.string(10),
            preview_mime: c.string(13),
            width: c.i64_or0(16),
            height: c.i64_or0(17),
            duration_ms: c.i64_or0(25),
            index: c.i64_or0(26),
            title: c.string(66),
            subtitle: c.string(67),
            action_url: c.string(65),
            expires_ms: c.i64_or0(7).max(c.i64_or0(12)),
            list_description: None,
        }),
        // threadKey 27, messageId 32, attachmentFbid 34, attachmentType 29; filename 0,
        // filesize 1, playableUrl 3 (expires 5, mime 6), previewUrl 8 (expires 10, mime 11),
        // previewWidth 14, previewHeight 15, playableDurationMs 22, attachmentIndex 23,
        // titleText 38, subtitleText 39 (`LSInsertBlobAttachment`).
        "insertBlobAttachment" => Proc::Attachment(Attachment {
            thread_key: c.i64(27)?,
            message_id: c.string(32)?,
            fbid: c.id_string(34).unwrap_or_default(),
            kind: c.i64_or0(29),
            filename: c.string(0),
            filesize: c.i64_or0(1),
            playable_url: c.string(3),
            playable_mime: c.string(6),
            preview_url: c.string(8),
            preview_mime: c.string(11),
            width: c.i64_or0(14),
            height: c.i64_or0(15),
            duration_ms: c.i64_or0(22),
            index: c.i64_or0(23),
            title: c.string(38),
            subtitle: c.string(39),
            action_url: None,
            expires_ms: c.i64_or0(5).max(c.i64_or0(10)),
            list_description: None,
        }),
        // threadKey 14, messageId 18, attachmentFbid 19; playableUrl 0 (expires 2, mime 3),
        // previewUrl 4 (expires 6, mime 7), previewWidth 9, previewHeight 10, attachmentIndex 12,
        // accessibilitySummaryText 13, imageUrl 20 (`LSInsertStickerAttachment`).
        "insertStickerAttachment" => Proc::Attachment(Attachment {
            thread_key: c.i64(14)?,
            message_id: c.string(18)?,
            fbid: c.id_string(19).unwrap_or_default(),
            kind: kind::STICKER,
            playable_url: c.string(0).or_else(|| c.string(20)),
            playable_mime: c.string(3),
            preview_url: c.string(4),
            preview_mime: c.string(7),
            width: c.i64_or0(9),
            height: c.i64_or0(10),
            index: c.i64_or0(12),
            title: c.string(13),
            expires_ms: c.i64_or0(2).max(c.i64_or0(6)),
            ..Default::default()
        }),
        // threadKey 25, messageId 30, attachmentFbid 32, attachmentType 27; previewUrl 8
        // (expires 10, mime 11), previewWidth 13, previewHeight 14, attachmentIndex 20,
        // imageUrl 54, actionUrl 57, titleText 58, subtitleText 59 (`LSInsertXmaAttachment`).
        "insertXmaAttachment" => Proc::Attachment(Attachment {
            thread_key: c.i64(25)?,
            message_id: c.string(30)?,
            fbid: c.id_string(32).unwrap_or_default(),
            kind: c.i64(27).filter(|k| *k != 0).unwrap_or(kind::XMA),
            filename: c.string(1),
            filesize: c.i64_or0(2),
            playable_url: c.string(4),
            playable_mime: c.string(7),
            preview_url: c.string(8).or_else(|| c.string(54)),
            preview_mime: c.string(11),
            width: c.i64_or0(13),
            height: c.i64_or0(14),
            index: c.i64_or0(20),
            title: c.string(58),
            subtitle: c.string(59),
            action_url: c.string(57),
            // listItemsDescriptionText 70.
            list_description: c.string(70),
            expires_ms: c.i64_or0(6).max(c.i64_or0(10)),
            duration_ms: 0,
        }),
        // pollId 0, threadKey 1, lastUpdateMessageId 2, its timestamp 3, its event type 4
        // (1 created, 2 voted on a new answer, 3 answer added, 4 voted, 5 several).
        "addPollForThread" => Proc::Poll {
            poll_id: c.i64(0)?,
            thread_key: c.i64(1)?,
            message_id: c.string(2),
            timestamp_ms: c.i64_or0(3),
            event_type: c.i64_or0(4),
        },
        // pollId 0, threadKey 1, messageId 2, timestamp 3, event type 4 (text 5).
        "updatePollAdminMessageSummary" => Proc::Poll {
            poll_id: c.i64(0)?,
            thread_key: c.i64(1)?,
            message_id: c.string(2),
            timestamp_ms: c.i64_or0(3),
            event_type: c.i64_or0(4),
        },
        // threadKey 0, pollId 1, messageId 2, timestamp 3, event type 4.
        "verifyPollExists" => Proc::Poll {
            poll_id: c.i64(1)?,
            thread_key: c.i64(0)?,
            message_id: c.string(2),
            timestamp_ms: c.i64_or0(3),
            event_type: c.i64_or0(4),
        },
        // optionId 0, pollId 1, optionText 2, sort keys 3 (votes) and 4 (creation); the V2 form
        // adds threadKey 5, messageTimestamp 6, messageId 7, event type 8.
        "addPollOption" | "addPollOptionV2" => Proc::PollOption {
            option_id: c.i64(0)?,
            poll_id: c.i64(1)?,
            text: c.string(2).unwrap_or_default(),
            sort_key: c.i64_or0(4),
            thread_key: c.i64(5),
        },
        // optionId 0, pollId 1, contactId 2, timestampMs 3 (V2: threadKey 5).
        "addPollVote" | "addPollVoteV2" | "removePollVote" | "removePollVoteV2" => Proc::PollVote {
            option_id: c.i64(0)?,
            poll_id: c.i64(1)?,
            contact_id: c.i64(2)?,
            timestamp_ms: c.i64_or0(3),
            add: c.name.starts_with("add"),
            thread_key: c.i64(5),
        },
        // threadKey 0, threadPictureUrl 1 (`LSSetThreadImageURL`).
        "setThreadImageURL" => Proc::ThreadImage { thread_key: c.i64(0)?, url: c.string(1) },
        // threadKey 0, status 2 (1: waiting for an answer).
        "deleteThenInsertMessageRequest" => Proc::MessageRequest { thread_key: c.i64(0)?, pending: c.i64_or0(2) == 1 },
        "deleteMessageRequest" => Proc::MessageRequest { thread_key: c.i64(0)?, pending: false },
        // threadKey 0 (`LSMoveThreadToArchivedFolder`; `LSMoveThreadToInboxAndUpdateParent`,
        // whose arg 1 is the new parent).
        "moveThreadToArchivedFolder" => Proc::Archived { thread_key: c.i64(0)?, archived: true },
        "moveThreadToInboxAndUpdateParent" => Proc::Archived { thread_key: c.i64(0)?, archived: false },
        // threadKey 0, messageId 1 (`LSDeleteMessage`).
        "deleteMessage" => Proc::DeleteMessage { thread_key: c.i64(0)?, message_id: c.string(1)? },
        // messageId 0, authority 1, text 2, editCount 3 (`LSEditMessage`).
        "editMessage" => Proc::EditMessage { message_id: c.string(0)?, text: c.string(2), edit_count: c.i64_or0(3) },
        "upsertReaction" => Proc::Reaction {
            thread_key: c.i64(0)?,
            timestamp_ms: c.i64_or0(1),
            message_id: c.string(2)?,
            actor_id: c.i64(3)?,
            reaction: c.string(4),
        },
        "deleteReaction" => Proc::RemoveReaction { thread_key: c.i64(0)?, message_id: c.string(1)?, actor_id: c.i64(2)? },
        "updateTypingIndicator" => Proc::Typing { thread_key: c.i64(0)?, sender_id: c.i64_or0(1), typing: c.bool(2) },
        // database 0, epoch 1, previous cursor 2, new cursor 3.
        "executeFirstBlockForSyncTransactionV4" | "executeFirstBlockForSyncTransaction" => {
            Proc::SyncCursor { database: c.i64(0)?, cursor: c.string(3).filter(|s| s != "dummy_cursor") }
        }
        "removeTask" => Proc::TaskDone { task_id: c.i64(0)? },
        "insertNewMessageRange" => Proc::MessageRange { thread_key: c.i64(0)?, min_timestamp_ms: c.i64_or0(5), has_more_before: Some(c.bool(7)) },
        "updateExistingMessageRange" => Proc::MessageRange { thread_key: c.i64(0)?, min_timestamp_ms: c.i64_or0(1), has_more_before: None },
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn calls_and_literals() {
        let step = json!([1, [5, "p", [19, "-9007199254740993"], [9], "s", true, 1.5, [16, "b"], [20, [19, "7"]]]]);
        let calls = decode(&step).unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].name, "p");
        assert_eq!(
            calls[0].args,
            vec![
                LsValue::I64(-9007199254740993),
                LsValue::Null,
                LsValue::Str("s".into()),
                LsValue::Bool(true),
                LsValue::F64(1.5),
                LsValue::Str("b".into()),
                LsValue::I64(7)
            ]
        );
    }

    #[test]
    fn a_sync_transaction() {
        // The shape of a page-preloaded answer (values changed).
        let step = json!([1,
            [1, [4, 0, 1, [5, "executeFirstBlockForSyncTransactionV4", [19, "1"], [19, "0"], [9], "CURSOR", [19, "53"], [19, "2"], false, [19, "0"], false, [19, "3"], [9]]],
                [23, [2, 0], [1,
                    [1, [5, "upsertSyncGroupThreadsRange", [19, "1"]]],
                    [1, [3, 1, [50]], [1, [3, 2, [51, [2, 1], [19, "17"]]]], [1, [3, 2, [51, [2, 1], [19, "18"]]]],
                        [5, "updateSyncGroupForThreadType", [2, 1], [19, "1"]]]]]],
            [1, [5, "executeFinallyBlockForSyncTransaction", true, [19, "1"], [19, "0"]]]]);
        let calls = decode(&step).unwrap();
        let names: Vec<&str> = calls.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["executeFirstBlockForSyncTransactionV4", "upsertSyncGroupThreadsRange", "updateSyncGroupForThreadType", "executeFinallyBlockForSyncTransaction"]);
        assert_eq!(calls[2].args[0], LsValue::Array(vec![LsValue::I64(17), LsValue::I64(18)]));
        assert_eq!(typed(&calls[0]), Some(Proc::SyncCursor { database: 1, cursor: Some("CURSOR".into()) }));
    }

    /// A call with these arguments at these positions (the others null).
    fn call(name: &str, args: &[(usize, LsValue)]) -> Call {
        let n = args.iter().map(|a| a.0).max().map_or(0, |m| m + 1);
        let mut v = vec![LsValue::Null; n];
        for (i, a) in args {
            v[*i] = a.clone();
        }
        Call { name: name.into(), args: v }
    }

    #[test]
    fn mentions_of_a_message() {
        use LsValue::{I64, Str};
        let m = call("insertMessage", &[
            (0, Str("Hi @Ann and @Bob".into())), (3, I64(7)), (8, Str("mid.1".into())),
            (19, Str("12,3".into())), (20, Str("4,4".into())), (21, Str("200,100".into())), (22, Str("p,p".into())),
        ]);
        let Some(Proc::Message(m)) = typed(&m) else { panic!() };
        assert_eq!(m.mentions, vec![
            Mention { id: 100, offset: 3, length: 4, kind: "p".into() },
            Mention { id: 200, offset: 12, length: 4, kind: "p".into() },
        ]);
        // Lists that don't line up: no mentions rather than wrong ones.
        assert!(parse_mentions(Some("1,2"), Some("0"), Some("1"), Some("p")).is_empty());
        assert!(parse_mentions(Some("x"), Some("0"), Some("1"), Some("p")).is_empty());
        assert!(parse_mentions(None, None, None, None).is_empty());
        let data = mention_data(&m.mentions);
        assert_eq!(data, serde_json::json!({ "mention_ids": "100,200", "mention_offsets": "3,12", "mention_lengths": "4,4", "mention_types": "p,p" }));
    }

    #[test]
    fn sequence_bumps() {
        use LsValue::{Bool, I64, Str};
        let first = |db: i64| call("executeFirstBlockForSyncTransactionV4", &[(0, I64(db)), (1, I64(0)), (2, Str("CUR".into())), (3, Str("NEXT".into()))]);
        let seq = call("upsertSequenceId", &[(0, I64(5501))]);
        let fin = call("executeFinallyBlockForSyncTransaction", &[(0, Bool(true)), (1, I64(1))]);
        assert_eq!(sequence_bump(&[first(1), seq.clone(), fin.clone()]), Some(Some("CUR".into())));
        // Another database, rows with it, or no sequence: not a bump.
        assert_eq!(sequence_bump(&[first(2), seq.clone(), fin.clone()]), None);
        assert_eq!(sequence_bump(&[first(1), seq.clone(), call("insertMessage", &[(3, I64(1)), (8, Str("m".into()))]), fin.clone()]), None);
        assert_eq!(sequence_bump(&[first(1), fin.clone()]), None);
        assert_eq!(sequence_bump(&[first(1), first(1), seq]), None);
        assert_eq!(first_blocks(&[first(1)]), vec![(1, Some("CUR".into()), Some("NEXT".into()))]);
    }

    #[test]
    fn message_ranges() {
        use LsValue::{Bool, I64, Str};
        let r = call("insertNewMessageRange", &[(0, I64(77)), (3, Str("mid.a".into())), (5, I64(1_700_000_000_000)), (7, Bool(false))]);
        assert_eq!(typed(&r), Some(Proc::MessageRange { thread_key: 77, min_timestamp_ms: 1_700_000_000_000, has_more_before: Some(false) }));
        let r = call("insertNewMessageRange", &[(0, I64(77)), (5, I64(5)), (7, Bool(true))]);
        assert_eq!(typed(&r), Some(Proc::MessageRange { thread_key: 77, min_timestamp_ms: 5, has_more_before: Some(true) }));
        let u = call("updateExistingMessageRange", &[(0, I64(77)), (1, I64(9)), (2, Bool(true)), (3, Bool(false))]);
        assert_eq!(typed(&u), Some(Proc::MessageRange { thread_key: 77, min_timestamp_ms: 9, has_more_before: None }));
        assert_eq!(typed(&u).and_then(|p| p.thread_key()), Some(77));
    }

    #[test]
    fn sync_blocks_and_what_is_left() {
        use LsValue::{Bool, I64, Str};
        let b = |cur: Option<&str>, next: &str, status: i64| {
            let mut args = vec![(0, I64(1)), (1, I64(0)), (3, Str(next.into())), (5, I64(status)), (6, Bool(false))];
            if let Some(c) = cur {
                args.push((2, Str(c.into())));
            }
            sync_blocks(&[call("executeFirstBlockForSyncTransactionV4", &args)]).remove(0)
        };
        assert_eq!(b(Some("A"), "B", 2).more_after(Some("A")), Some("B"));
        assert_eq!(b(None, "B", 2).more_after(None), Some("B"));
        assert_eq!(b(Some("B"), "B", 2).more_after(Some("A")), None);
        assert_eq!(b(Some("A"), "B", 2).more_after(Some("B")), None);
        assert_eq!(b(Some("A"), "dummy_cursor", 2).more_after(Some("A")), None);
        assert!(b(Some("A"), "B", SYNC_STATUS_RESYNC).is_reset());
        assert!(!b(Some("A"), "B", 2).is_reset());
    }

    #[test]
    fn thread_reads_in_both_forms() {
        use LsValue::I64;
        let old = call("markThreadRead", &[(0, I64(1_764_000_000_000)), (1, I64(556))]);
        assert_eq!(typed(&old), Some(Proc::ThreadRead { thread_key: 556, watermark_ms: 1_764_000_000_000 }));
        let v2 = call("markThreadReadV2", &[(0, I64(556)), (1, I64(1_764_000_000_001))]);
        assert_eq!(typed(&v2), Some(Proc::ThreadRead { thread_key: 556, watermark_ms: 1_764_000_000_001 }));
        assert_eq!(typed(&call("markThreadReadV2", &[])), None);
    }

    #[test]
    fn attachments_polls_requests() {
        use LsValue::{I64, Str};
        let c = call("insertAttachment", &[
            (1, Str("a.pdf".into())), (2, I64(10)), (5, Str("https://cdn.fbsbx.com/a".into())), (8, Str("application/pdf".into())),
            (26, I64(0)), (32, I64(5)), (34, I64(6)), (37, Str("mid.$x".into())), (39, Str("88".into())),
        ]);
        let Some(Proc::Attachment(a)) = typed(&c) else { panic!() };
        assert_eq!((a.thread_key, a.message_id.as_str(), a.fbid.as_str(), a.kind, a.filesize), (5, "mid.$x", "88", kind::FILE, 10));
        assert_eq!((a.filename.as_deref(), a.playable_mime.as_deref()), (Some("a.pdf"), Some("application/pdf")));
        let x = call("insertXmaAttachment", &[(25, I64(5)), (27, I64(0)), (30, Str("mid.$p".into())), (32, I64(7)), (70, Str("Q?".into()))]);
        let Some(Proc::Attachment(x)) = typed(&x) else { panic!() };
        assert_eq!((x.kind, x.fbid.as_str(), x.list_description.as_deref()), (kind::XMA, "7", Some("Q?")));
        let p = call("addPollForThread", &[(0, I64(7)), (1, I64(5)), (2, Str("mid.$p".into())), (3, I64(9)), (4, I64(1))]);
        assert_eq!(typed(&p), Some(Proc::Poll { poll_id: 7, thread_key: 5, message_id: Some("mid.$p".into()), timestamp_ms: 9, event_type: 1 }));
        let v = call("removePollVoteV2", &[(0, I64(11)), (1, I64(7)), (2, I64(3)), (3, I64(9)), (5, I64(5))]);
        assert_eq!(typed(&v), Some(Proc::PollVote { poll_id: 7, option_id: 11, contact_id: 3, timestamp_ms: 9, add: false, thread_key: Some(5) }));
        let r = call("deleteThenInsertMessageRequest", &[(0, I64(5)), (2, I64(1))]);
        assert_eq!(typed(&r), Some(Proc::MessageRequest { thread_key: 5, pending: true }));
        let r = call("deleteMessageRequest", &[(0, I64(5))]);
        assert_eq!(typed(&r), Some(Proc::MessageRequest { thread_key: 5, pending: false }));
    }

    /// A chat archived or brought back on another device, and a thread row's folder.
    #[test]
    fn archive_moves_and_folders() {
        use LsValue::{I64, Str};
        let a = call("moveThreadToArchivedFolder", &[(0, I64(5))]);
        assert_eq!(typed(&a), Some(Proc::Archived { thread_key: 5, archived: true }));
        let b = call("moveThreadToInboxAndUpdateParent", &[(0, I64(5)), (1, I64(-1))]);
        assert_eq!(typed(&b), Some(Proc::Archived { thread_key: 5, archived: false }));
        assert_eq!(typed(&a).unwrap().thread_key(), Some(5));
        let row = |folder: &str| {
            let t = call("updateOrInsertThread", &[(7, I64(5)), (9, I64(1)), (10, Str(folder.into()))]);
            let Some(Proc::Thread(t)) = typed(&t) else { panic!() };
            t.archived()
        };
        assert_eq!(row("archived"), Some(true));
        assert_eq!(row("e2ee_cutover_archived"), Some(true));
        assert_eq!(row("inbox"), Some(false));
        assert_eq!(row("e2ee_cutover"), Some(false));
        assert_eq!(row("pending"), None, "a request says nothing of the archive");
        assert_eq!(Thread::default().archived(), None);
    }

    #[test]
    fn maps_and_else() {
        let step = json!([1,
            [3, 4, [53]],
            [55, [2, 4], "otid", "12"],
            [55, [2, 4], "n", [19, "3"]],
            [23, false, [5, "no"], [5, "yes", [2, 4]]]]);
        let calls = decode(&step).unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].name, "yes");
        let LsValue::Map(m) = &calls[0].args[0] else { panic!() };
        assert_eq!(m["otid"], LsValue::Str("12".into()));
        assert_eq!(m["n"], LsValue::I64(3));
    }

    #[test]
    fn payload_as_string_and_errors() {
        let p = json!({"payload": "{\"name\":null,\"step\":[1,[5,\"removeTask\",[19,\"4\"],[9]]]}"});
        let calls = decode_payload(&p["payload"]).unwrap();
        assert_eq!(typed(&calls[0]), Some(Proc::TaskDone { task_id: 4 }));
        assert!(decode(&json!([1, [19, "x"]])).is_err());
        assert!(decode(&json!([1, [5]])).is_err());
        // Too deep a program is refused rather than overflowing the stack.
        let mut deep = json!([5, "p"]);
        for _ in 0..500 {
            deep = json!([1, deep]);
        }
        assert!(decode(&deep).is_err());
        // Unknown opcodes give null and don't stop the program.
        let calls = decode(&json!([1, [5, "a", [77, 1]], [5, "b"]])).unwrap();
        assert_eq!(calls.len(), 2);
        assert!(calls[0].args[0].is_null());
    }

    #[test]
    fn typed_thread_contact_message() {
        let mut args: Vec<Json> = vec![json!([9]); 114];
        args[0] = json!([19, "1700000000000"]);
        args[1] = json!([19, "1600000000000"]);
        args[3] = json!("Group");
        args[7] = json!([19, "123456789012345"]);
        args[9] = json!([19, "2"]);
        args[10] = json!("inbox");
        let mut call = vec![json!(5), json!("updateOrInsertThread")];
        call.extend(args);
        let calls = decode(&Json::Array(call)).unwrap();
        let Some(Proc::Thread(t)) = typed(&calls[0]) else { panic!() };
        assert_eq!((t.thread_key, t.thread_type, t.name.as_deref()), (123456789012345, 2, Some("Group")));
        assert!(t.is_group() && !t.is_e2ee() && t.unread());

        let mut c = vec![json!(5), json!("verifyContactRowExists"), json!([19, "42"]), json!([19, "1"]), json!("https://p"), json!("Ann B")];
        c.extend(vec![json!([9]); 19]);
        let calls = decode(&Json::Array(c)).unwrap();
        let Some(Proc::Contact(k)) = typed(&calls[0]) else { panic!() };
        assert_eq!((k.id, k.name.as_deref(), k.picture_url.as_deref(), k.complete), (42, Some("Ann B"), Some("https://p"), false));

        let mut m: Vec<Json> = vec![json!([9]); 81];
        m[0] = json!("hi");
        m[3] = json!([19, "7"]);
        m[5] = json!([19, "1700000000001"]);
        m[8] = json!("mid.$abc");
        m[9] = json!("7000000000000000001");
        m[10] = json!([19, "42"]);
        let mut call = vec![json!(5), json!("insertMessage")];
        call.extend(m);
        let calls = decode(&Json::Array(call)).unwrap();
        let Some(Proc::Message(msg)) = typed(&calls[0]) else { panic!() };
        assert_eq!((msg.thread_key, msg.sender_id, msg.text.as_deref(), msg.message_id.as_str()), (7, 42, Some("hi"), "mid.$abc"));
        assert_eq!(msg.offline_threading_id.as_deref(), Some("7000000000000000001"));
    }
}
