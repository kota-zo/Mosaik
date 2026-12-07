//! The core's own database: every network writes its chats and messages here, in one shape,
//! and the apps read from it. Network sessions keep their protocol state in their own files.

use std::path::Path;
use std::sync::Mutex;

use rusqlite::{Connection, OptionalExtension, params};

use crate::{Chat, ChatKind, Content, Message, Network, Status};

const SCHEMA: &str = r#"
PRAGMA journal_mode = WAL;
CREATE TABLE IF NOT EXISTS chat (
    id        TEXT PRIMARY KEY,      -- "<network>:<account>:<network chat id>"
    network   TEXT NOT NULL,
    account   TEXT NOT NULL,
    remote_id TEXT NOT NULL,         -- the network's own chat ID
    kind      TEXT NOT NULL,         -- direct, group, channel
    name      TEXT NOT NULL DEFAULT '',
    avatar    TEXT NOT NULL DEFAULT '',
    last_ts   INTEGER NOT NULL DEFAULT 0,
    last_text TEXT NOT NULL DEFAULT '',
    unread    INTEGER NOT NULL DEFAULT 0,
    muted     INTEGER NOT NULL DEFAULT 0,
    archived  INTEGER NOT NULL DEFAULT 0,
    pinned    INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS chat_last ON chat(last_ts DESC);
CREATE TABLE IF NOT EXISTS message (
    chat      TEXT NOT NULL,
    id        TEXT NOT NULL,         -- the network's message ID
    sender    TEXT NOT NULL,
    sender_name TEXT NOT NULL DEFAULT '',
    mine      INTEGER NOT NULL,
    ts        INTEGER NOT NULL,      -- Unix ms
    content   TEXT NOT NULL,         -- JSON of Content
    reply_to  TEXT,
    status    TEXT NOT NULL DEFAULT 'sent',
    edited    INTEGER NOT NULL DEFAULT 0,
    deleted   INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (chat, id)
);
CREATE INDEX IF NOT EXISTS message_ts ON message(chat, ts DESC);
CREATE TABLE IF NOT EXISTS setting (key TEXT PRIMARY KEY, value TEXT NOT NULL);
"#;

pub struct Store {
    db: Mutex<Connection>,
}

impl Store {
    pub fn open(dir: &Path) -> rusqlite::Result<Self> {
        let db = crate::at_rest::open_db(&dir.join("omnicore.db"))?;
        db.execute_batch(SCHEMA)?;
        Ok(Self { db: Mutex::new(db) })
    }

    fn db(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.db.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn setting(&self, key: &str) -> Option<String> {
        self.db()
            .query_row("SELECT value FROM setting WHERE key=?", [key], |r| r.get(0))
            .optional()
            .ok()
            .flatten()
    }

    pub fn set_setting(&self, key: &str, value: &str) {
        let _ = self.db().execute(
            "INSERT INTO setting(key, value) VALUES (?, ?) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            params![key, value],
        );
    }

    /// Creates the chat if it is new; a non-empty name replaces the stored one.
    pub fn upsert_chat(&self, network: Network, account: &str, remote_id: &str, kind: ChatKind, name: &str) -> String {
        let id = chat_id(network, account, remote_id);
        let _ = self.db().execute(
            "INSERT INTO chat(id, network, account, remote_id, kind, name) VALUES (?, ?, ?, ?, ?, ?)
             ON CONFLICT(id) DO UPDATE SET name = CASE WHEN excluded.name <> '' THEN excluded.name ELSE chat.name END",
            params![id, network.key(), account, remote_id, kind.key(), name],
        );
        id
    }

    pub fn remote_of(&self, chat: &str) -> Option<(Network, String, String)> {
        self.db()
            .query_row("SELECT network, account, remote_id FROM chat WHERE id=?", [chat], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?))
            })
            .optional()
            .ok()
            .flatten()
            .and_then(|(n, a, r)| Some((Network::from_key(&n)?, a, r)))
    }

    /// Stores a message (a repeat of a known one is ignored) and moves its chat up. Returns
    /// whether it was new.
    pub fn add_message(&self, m: &Message) -> bool {
        let db = self.db();
        let content = serde_content(&m.content);
        let added = db
            .execute(
                "INSERT OR IGNORE INTO message(chat, id, sender, sender_name, mine, ts, content, reply_to, status)
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
                params![m.chat, m.id, m.sender, m.sender_name, m.mine, m.ts, content, m.reply_to, m.status.key()],
            )
            .unwrap_or(0)
            > 0;
        if added {
            let _ = db.execute(
                "UPDATE chat SET last_ts = ?2, last_text = ?3, unread = unread + ?4 WHERE id = ?1 AND last_ts <= ?2",
                params![m.chat, m.ts, m.content.preview(), if m.mine { 0 } else { 1 }],
            );
        }
        added
    }

    pub fn has_message(&self, chat: &str, id: &str) -> bool {
        self.db().query_row("SELECT 1 FROM message WHERE chat=? AND id=?", [chat, id], |_| Ok(())).is_ok()
    }

    pub fn set_status(&self, chat: &str, id: &str, status: Status) -> bool {
        // A status only moves forward (a late "delivered" doesn't undo "read").
        self.db()
            .execute(
                "UPDATE message SET status=?3 WHERE chat=?1 AND id=?2 AND mine=1 AND
                 (CASE status WHEN 'pending' THEN 0 WHEN 'sent' THEN 1 WHEN 'delivered' THEN 2 WHEN 'read' THEN 3 WHEN 'played' THEN 4 ELSE -1 END)
                 < (CASE ?3 WHEN 'pending' THEN 0 WHEN 'sent' THEN 1 WHEN 'delivered' THEN 2 WHEN 'read' THEN 3 WHEN 'played' THEN 4 ELSE 5 END)",
                params![chat, id, status.key()],
            )
            .unwrap_or(0)
            > 0
    }

    pub fn mark_read(&self, chat: &str) {
        let _ = self.db().execute("UPDATE chat SET unread=0 WHERE id=?", [chat]);
    }

    /// The newest unread messages of a chat (to tell the network they were read).
    pub fn unread_ids(&self, chat: &str, limit: u32) -> Vec<(String, String)> {
        let db = self.db();
        let Ok(mut q) = db.prepare("SELECT id, sender FROM message WHERE chat=? AND mine=0 ORDER BY ts DESC LIMIT ?") else {
            return vec![];
        };
        q.query_map(params![chat, limit], |r| Ok((r.get(0)?, r.get(1)?)))
            .map(|rows| rows.flatten().collect())
            .unwrap_or_default()
    }

    pub fn chats(&self) -> Vec<Chat> {
        let db = self.db();
        let Ok(mut q) = db.prepare(
            "SELECT id, network, account, kind, name, avatar, last_ts, last_text, unread, muted, archived, pinned
             FROM chat ORDER BY pinned DESC, last_ts DESC",
        ) else {
            return vec![];
        };
        q.query_map([], |r| {
            Ok(Chat {
                id: r.get(0)?,
                network: Network::from_key(&r.get::<_, String>(1)?).unwrap_or(Network::Whatsapp),
                account: r.get(2)?,
                kind: ChatKind::from_key(&r.get::<_, String>(3)?),
                name: r.get(4)?,
                avatar: r.get(5)?,
                last_ts: r.get(6)?,
                last_text: r.get(7)?,
                unread: r.get(8)?,
                muted: r.get(9)?,
                archived: r.get(10)?,
                pinned: r.get(11)?,
            })
        })
        .map(|rows| rows.flatten().collect())
        .unwrap_or_default()
    }

    pub fn messages(&self, chat: &str, before: Option<i64>, limit: u32) -> Vec<Message> {
        let db = self.db();
        let Ok(mut q) = db.prepare(
            "SELECT chat, id, sender, sender_name, mine, ts, content, reply_to, status, edited, deleted
             FROM message WHERE chat=? AND ts < ? ORDER BY ts DESC LIMIT ?",
        ) else {
            return vec![];
        };
        let mut out: Vec<Message> = q
            .query_map(params![chat, before.unwrap_or(i64::MAX), limit], |r| {
                Ok(Message {
                    chat: r.get(0)?,
                    id: r.get(1)?,
                    sender: r.get(2)?,
                    sender_name: r.get(3)?,
                    mine: r.get(4)?,
                    ts: r.get(5)?,
                    content: parse_content(&r.get::<_, String>(6)?),
                    reply_to: r.get(7)?,
                    status: Status::from_key(&r.get::<_, String>(8)?),
                    edited: r.get(9)?,
                    deleted: r.get(10)?,
                })
            })
            .map(|rows| rows.flatten().collect())
            .unwrap_or_default();
        out.reverse(); // oldest first, as a chat reads
        out
    }
}

pub fn chat_id(network: Network, account: &str, remote_id: &str) -> String {
    format!("{}:{}:{}", network.key(), account, remote_id)
}

// Content is stored as a small tagged string: "kind\u{1f}field\u{1f}field…" (no serde needed).
const SEP: char = '\u{1f}';

fn serde_content(c: &Content) -> String {
    match c {
        Content::Text { text } => format!("text{SEP}{text}"),
        Content::Media { kind, caption, mime } => format!("media{SEP}{kind}{SEP}{mime}{SEP}{caption}"),
        Content::Unsupported { label } => format!("unsupported{SEP}{label}"),
    }
}

fn parse_content(s: &str) -> Content {
    let mut p = s.splitn(4, SEP);
    match p.next() {
        Some("text") => Content::Text { text: p.next().unwrap_or("").to_string() },
        Some("media") => {
            let kind = p.next().unwrap_or("").to_string();
            let mime = p.next().unwrap_or("").to_string();
            Content::Media { kind, mime, caption: p.next().unwrap_or("").to_string() }
        }
        _ => Content::Unsupported { label: s.split(SEP).nth(1).unwrap_or("").to_string() },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chats_and_messages() {
        let dir = std::env::temp_dir().join(format!("omnicore-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let s = Store::open(&dir).unwrap();
        let id = s.upsert_chat(Network::Whatsapp, "me", "123@s.whatsapp.net", ChatKind::Direct, "Ann");
        let m = Message {
            chat: id.clone(), id: "A1".into(), sender: "123".into(), sender_name: "Ann".into(), mine: false, ts: 1000,
            content: Content::Text { text: "hi".into() }, reply_to: None, status: Status::Sent, edited: false, deleted: false,
        };
        assert!(s.add_message(&m));
        assert!(!s.add_message(&m), "a repeat is ignored");
        let chats = s.chats();
        assert_eq!(chats.len(), 1);
        assert_eq!(chats[0].unread, 1);
        assert_eq!(chats[0].last_text, "hi");
        let mine = Message { id: "B1".into(), mine: true, ts: 2000, status: Status::Pending, ..m.clone() };
        s.add_message(&mine);
        assert!(s.set_status(&id, "B1", Status::Read));
        assert!(!s.set_status(&id, "B1", Status::Delivered), "status only moves forward");
        let msgs = s.messages(&id, None, 10);
        assert_eq!(msgs.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), ["A1", "B1"]);
        assert!(matches!(msgs[1].status, Status::Read));
        std::fs::remove_dir_all(&dir).ok();
    }
}
