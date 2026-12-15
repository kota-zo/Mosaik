//! A Google Messages message (as the phone sends it, decrypted) read into what Mosaik shows:
//! its parts (text, media), reactions, reply and status. Field numbers are those of Google
//! Messages for web's own messages; mautrix-gmessages (AGPL) was read as a description only.

use crate::tt::pb::{self, Msg};

// Message statuses (MessageStatus.status).
pub const OUTGOING_COMPLETE: u64 = 1;
pub const OUTGOING_DELIVERED: u64 = 2;
pub const OUTGOING_DISPLAYED: u64 = 11;
pub const OUTGOING_DELETED: u64 = 23;
pub const INCOMING_DELETED: u64 = 117;
pub const MESSAGE_DELETED: u64 = 300;

/// What a status means for one of our messages, as Mosaik shows it.
#[derive(Debug, PartialEq)]
pub enum Outgoing {
    /// Still with the phone (sending, waiting to retry…): nothing to change.
    Pending,
    Sent,
    Delivered,
    Read,
    /// The phone gave up: why, in plain words.
    Failed(&'static str),
}

pub fn outgoing(status: u64) -> Outgoing {
    match status {
        OUTGOING_COMPLETE => Outgoing::Sent,
        OUTGOING_DELIVERED => Outgoing::Delivered,
        OUTGOING_DISPLAYED => Outgoing::Read,
        9 => Outgoing::Failed("This number can't get messages from here."),
        13 => Outgoing::Failed("Too large to send."),
        8 | 12 | 17 | 18 | 19 | 21 | 22 | 24 | 25 | 26 | 27 => Outgoing::Failed("The phone couldn't send it."),
        _ => Outgoing::Pending,
    }
}

/// Media of a message: where to download it and the key that opens it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Media {
    pub id: String,
    pub key: Vec<u8>,
    pub thumb_id: String,
    pub thumb_key: Vec<u8>,
    pub name: String,
    pub size: i64,
    pub mime: String,
    pub w: i64,
    pub h: i64,
}

impl Media {
    fn parse(b: &[u8]) -> Media {
        let m = Msg::parse(b);
        let dims = m.msg(6);
        let mut mime = m.str(14);
        if mime.is_empty() {
            mime = super::media::mime_of_format(m.num(1)).to_string();
        }
        Media {
            id: m.str(2),
            key: m.bytes(11).to_vec(),
            thumb_id: m.str(9),
            thumb_key: m.bytes(12).to_vec(),
            name: m.str(4),
            size: m.num(5) as i64,
            mime,
            w: dims.num(1) as i64,
            h: dims.num(2) as i64,
        }
    }

    /// Whether the phone has put the file up yet (it downloads MMS and some RCS files first).
    pub fn ready(&self) -> bool {
        !self.id.is_empty() && self.key.len() == 32
    }

    /// The Matrix-like kind of message it makes.
    pub fn msgtype(&self) -> &'static str {
        match self.mime.split('/').next().unwrap_or_default() {
            "image" => "m.image",
            "video" => "m.video",
            "audio" => "m.audio",
            _ => "m.file",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Part {
    /// The part's own ID (a message with several photos has one per photo).
    pub action_id: String,
    pub text: String,
    pub media: Option<Media>,
}

#[derive(Debug, Default)]
pub struct Message {
    pub id: String,
    pub conv: String,
    pub status: u64,
    /// When it was sent (µs).
    pub ts_us: i64,
    pub sender: String,
    pub tmp_id: String,
    pub parts: Vec<Part>,
    /// Reactions: emoji → participant IDs.
    pub reactions: Vec<(String, Vec<String>)>,
    pub reply_to: String,
    pub subject: String,
}

impl Message {
    pub fn parse(b: &[u8]) -> Message {
        let m = Msg::parse(b);
        // Newer phones leave items 1 and 7 out: the IDs are then in items 24 and 23.
        let id = Some(m.str(1)).filter(|i| !i.is_empty()).unwrap_or_else(|| m.msg(24).str(1));
        let conv = Some(m.str(7)).filter(|i| !i.is_empty()).unwrap_or_else(|| m.msg(23).str(1));
        let mut parts = vec![];
        for info in m.all(10) {
            let i = Msg::parse(info);
            let action_id = i.str(1);
            if !i.bytes(2).is_empty() {
                parts.push(Part { action_id, text: i.msg(2).str(1), media: None });
            } else if !i.bytes(3).is_empty() {
                parts.push(Part { action_id, text: String::new(), media: Some(Media::parse(i.bytes(3))) });
            } else if !i.bytes(5).is_empty() {
                // A place: its text (an address or a maps link) and its map picture.
                let loc = i.msg(5);
                let media = Some(loc.bytes(1)).filter(|b| !b.is_empty()).map(Media::parse);
                parts.push(Part { action_id, text: loc.msg(2).str(1), media });
            }
        }
        let reactions = m
            .all(19)
            .into_iter()
            .filter_map(|r| {
                let r = Msg::parse(r);
                let emoji = reaction_emoji(&r.msg(1));
                let who: Vec<String> = r.all(2).into_iter().map(|p| String::from_utf8_lossy(p).into_owned()).collect();
                (!emoji.is_empty() && !who.is_empty()).then_some((emoji, who))
            })
            .collect();
        Message {
            id,
            conv,
            status: m.msg(4).num(2),
            ts_us: m.num(5) as i64,
            sender: m.str(9),
            tmp_id: m.str(12),
            parts,
            reactions,
            reply_to: m.msg(21).str(1),
            subject: m.str(14),
        }
    }

    pub fn mine(&self) -> bool {
        self.status < 100
    }

    /// Deleted (for everyone, or on the phone).
    pub fn deleted(&self) -> bool {
        matches!(self.status, MESSAGE_DELETED | OUTGOING_DELETED | INCOMING_DELETED)
    }

    /// A line of the chat's history (joined, renamed, protocol changes…), not a message.
    pub fn tombstone(&self) -> bool {
        (200..300).contains(&self.status)
    }

    /// The text of all its text parts (and its subject, an MMS's title, first).
    pub fn text(&self) -> String {
        let mut lines: Vec<&str> = vec![];
        if !self.subject.is_empty() {
            lines.push(&self.subject);
        }
        lines.extend(self.parts.iter().filter(|p| p.media.is_none() || !p.text.is_empty()).map(|p| p.text.as_str()).filter(|t| !t.is_empty()));
        lines.join("\n")
    }

    pub fn media(&self) -> Vec<&Part> {
        self.parts.iter().filter(|p| p.media.is_some()).collect()
    }
}

/// A reaction's emoji: its own text for a custom one, else the one its type stands for.
fn reaction_emoji(d: &Msg) -> String {
    let unicode = d.str(1);
    match d.num(2) {
        8 => unicode,
        // Google's animated reactions ("Emotify") have no text of their own.
        13 => String::new(),
        t => {
            let e = emoji_of_type(t);
            if e.is_empty() { unicode } else { e.to_string() }
        }
    }
}

fn emoji_of_type(t: u64) -> &'static str {
    match t {
        1 => "👍",
        2 => "😍",
        3 => "😂",
        4 => "😮",
        5 => "😥",
        6 => "😠",
        7 => "👎",
        9 => "🤔",
        10 => "😢",
        11 => "😡",
        12 => "❤️",
        _ => "",
    }
}

/// The reaction's data for a send: the emoji, and the type Google gives it (custom otherwise).
pub fn reaction_data(emoji: &str) -> Vec<u8> {
    let t = match emoji {
        "❤" => 12,
        e => (1..=12).find(|t| emoji_of_type(*t) == e).unwrap_or(8),
    };
    let mut d = vec![];
    pb::bytes(&mut d, 1, emoji.as_bytes());
    pb::num(&mut d, 2, t);
    d
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn text_part(text: &str) -> Vec<u8> {
        let mut c = vec![];
        pb::bytes(&mut c, 1, text.as_bytes());
        let mut i = vec![];
        pb::bytes(&mut i, 2, &c);
        i
    }

    pub fn media_part(action: &str, id: &str, mime: &str) -> Vec<u8> {
        let mut dims = vec![];
        pb::num(&mut dims, 1, 640);
        pb::num(&mut dims, 2, 480);
        let mut m = vec![];
        pb::num(&mut m, 1, 1);
        pb::bytes(&mut m, 2, id.as_bytes());
        pb::bytes(&mut m, 4, b"photo.jpg");
        pb::num(&mut m, 5, 1234);
        pb::bytes(&mut m, 6, &dims);
        if !id.is_empty() {
            pb::bytes(&mut m, 11, &[9u8; 32]);
        }
        pb::bytes(&mut m, 14, mime.as_bytes());
        let mut i = vec![];
        pb::bytes(&mut i, 1, action.as_bytes());
        pb::bytes(&mut i, 3, &m);
        i
    }

    /// A message as the phone sends it (the newer form: IDs in items 23 and 24).
    pub fn message(id: &str, conv: &str, status: u64, sender: &str, parts: &[Vec<u8>]) -> Vec<u8> {
        let mut st = vec![];
        pb::num(&mut st, 2, status);
        let mut idm = vec![];
        pb::bytes(&mut idm, 1, id.as_bytes());
        let mut cm = vec![];
        pb::bytes(&mut cm, 1, conv.as_bytes());
        let mut b = vec![];
        pb::bytes(&mut b, 4, &st);
        pb::num(&mut b, 5, 1_765_000_000_000_000);
        pb::bytes(&mut b, 9, sender.as_bytes());
        for p in parts {
            pb::bytes(&mut b, 10, p);
        }
        pb::bytes(&mut b, 23, &cm);
        pb::bytes(&mut b, 24, &idm);
        b
    }

    pub fn with_reaction(mut b: Vec<u8>, kind: u64, unicode: &str, who: &[&str]) -> Vec<u8> {
        let mut d = vec![];
        pb::bytes(&mut d, 1, unicode.as_bytes());
        pb::num(&mut d, 2, kind);
        let mut r = vec![];
        pb::bytes(&mut r, 1, &d);
        for w in who {
            pb::bytes(&mut r, 2, w.as_bytes());
        }
        pb::bytes(&mut b, 19, &r);
        b
    }

    pub fn with_reply(mut b: Vec<u8>, to: &str) -> Vec<u8> {
        let mut r = vec![];
        pb::bytes(&mut r, 1, to.as_bytes());
        pb::bytes(&mut b, 21, &r);
        b
    }

    #[test]
    fn a_message_with_text_photo_reaction_and_reply() {
        let b = message("m1", "c1", 100, "p2", &[text_part("hello"), media_part("a1", "media-1", "image/jpeg")]);
        let b = with_reply(with_reaction(with_reaction(b, 1, "", &["p3", "p4"]), 8, "🦄", &["p5"]), "m0");
        let m = Message::parse(&b);
        assert_eq!((m.id.as_str(), m.conv.as_str(), m.sender.as_str(), m.reply_to.as_str()), ("m1", "c1", "p2", "m0"));
        assert!(!m.mine() && !m.deleted() && !m.tombstone());
        assert_eq!(m.text(), "hello");
        let media = m.media();
        assert_eq!(media.len(), 1);
        let md = media[0].media.as_ref().unwrap();
        assert!(md.ready());
        assert_eq!((md.msgtype(), md.w, md.h, md.size, md.name.as_str()), ("m.image", 640, 480, 1234, "photo.jpg"));
        assert_eq!(m.reactions, vec![("👍".to_string(), vec!["p3".to_string(), "p4".to_string()]), ("🦄".to_string(), vec!["p5".to_string()])]);
    }

    #[test]
    fn media_not_yet_on_the_server_and_statuses() {
        let m = Message::parse(&message("m2", "c1", 105, "p2", &[media_part("a1", "", "")]));
        let md = m.media()[0].media.clone().unwrap();
        assert!(!md.ready());
        // The format stands for the type when the MIME type is missing.
        assert_eq!(md.mime, "image/jpeg");
        assert!(Message::parse(&message("m3", "c1", 300, "", &[])).deleted());
        assert!(Message::parse(&message("m3", "c1", 217, "", &[])).tombstone());
        assert_eq!(outgoing(2), Outgoing::Delivered);
        assert_eq!(outgoing(11), Outgoing::Read);
        assert_eq!(outgoing(5), Outgoing::Pending);
        assert!(matches!(outgoing(8), Outgoing::Failed(_)));
    }

    #[test]
    fn reactions_go_with_their_type() {
        let d = Msg::parse(&reaction_data("👍")).num(2);
        assert_eq!(d, 1);
        assert_eq!(Msg::parse(&reaction_data("❤")).num(2), 12);
        assert_eq!(Msg::parse(&reaction_data("🦄")).num(2), 8);
        assert_eq!(Msg::parse(&reaction_data("🦄")).str(1), "🦄");
    }
}
