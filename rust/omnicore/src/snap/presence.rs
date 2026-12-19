//! Who has a chat open and who is typing in it, from the real-time channel (path `pcs`).
//! Read in Snapchat's web client of 2026-11-21. Mosaik only listens: it never tells the others
//! that the user has the chat open.

use super::wire::{Fields, Value, WireResult, bytes, only};

/// A presence not renewed for this long is over (the web client's own limit).
pub(super) const EXPIRES_MS: u64 = 22_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Typing {
    No,
    Text,
    VoiceNote,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Presence {
    pub conversation: String,
    pub user: String,
    /// The chat is on their screen.
    pub here: bool,
    pub typing: Typing,
}

fn text(data: &[u8], tag: u32) -> WireResult<String> {
    Ok(str::from_utf8(bytes(data, tag)?.unwrap_or_default()).map_err(|_| "invalid UTF-8")?.to_ascii_lowercase())
}

/// `{1: {1: "presence", 2: data}}`, the data being `{2: sender, 4: states by "user[:session]",
/// 6: conversation, 7: the sender's session}`. The states also hold what the sender believes
/// of the others: only their own is read. `None` for anything else on the path (calls).
pub(super) fn decode(message: &[u8]) -> WireResult<Option<Presence>> {
    let payload = bytes(message, 1)?.unwrap_or_default();
    if bytes(payload, 1)? != Some(b"presence") {
        return Ok(None);
    }
    let data = bytes(payload, 2)?.ok_or("a presence without data")?;
    let (user, conversation) = (text(data, 2)?, text(data, 6)?);
    if user.is_empty() || conversation.is_empty() {
        return Err("a presence without its person or chat");
    }
    let session = match only(data, 7)? {
        Some(Value::Varint(v)) => v.to_string(),
        _ => "0".into(),
    };
    let key = format!("{user}:{session}");
    let mut state = 0u64;
    for field in Fields::new(data) {
        let (4, Value::Bytes(entry)) = field? else { continue };
        if text(entry, 1)? == key
            && let Some(Value::Varint(v)) = only(bytes(entry, 2)?.unwrap_or_default(), 1)? {
                state = v;
            }
    }
    // Bit 0: the chat is on screen; 4-5: 1 typing, 2 paused, 3 finished; 6-7: 1 a voice note;
    // 9-12: in the chat's camera or looking at its media.
    let typing = match ((state >> 4) & 3, (state >> 6) & 3) {
        (1, 1) => Typing::VoiceNote,
        (1, _) => Typing::Text,
        _ => Typing::No,
    };
    let here = state & 1 != 0 || (state >> 4) & 3 != 0 || (state >> 9) & 15 != 0;
    Ok(Some(Presence { conversation, user, here, typing }))
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    fn field(tag: u8, body: &[u8]) -> Vec<u8> {
        assert!(body.len() < 16384);
        let mut out = vec![tag << 3 | 2, (body.len() & 0x7f) as u8 | 0x80, (body.len() >> 7) as u8];
        out.extend_from_slice(body);
        out
    }

    pub(crate) fn message(user: &str, conversation: &str, states: &[(&str, u16)]) -> Vec<u8> {
        let mut data = field(2, user.as_bytes());
        for (key, bits) in states {
            let state = [0x08, (bits & 0x7f) as u8 | 0x80, (bits >> 7) as u8];
            data.extend(field(4, &[field(1, key.as_bytes()), field(2, &state)].concat()));
        }
        data.extend(field(6, conversation.as_bytes()));
        data.extend([0x38, 7]);
        field(1, &[field(1, b"presence"), field(2, &data)].concat())
    }

    #[test]
    fn only_the_senders_own_state_is_read() {
        let got = |bits| decode(&message("ANA", "C1", &[("me:3", 1), ("ana", 1), ("ana:7", bits)])).unwrap().unwrap();
        let p = got(0b1_0001);
        assert_eq!((p.user.as_str(), p.conversation.as_str(), p.here, p.typing), ("ana", "c1", true, Typing::Text));
        assert_eq!(got(0b101_0001).typing, Typing::VoiceNote);
        // Paused: still there, not typing.
        assert_eq!((got(0b10_0001).here, got(0b10_0001).typing), (true, Typing::No));
        // In the chat's camera.
        assert!(got(1 << 9).here);
        assert!(!got(0).here);
        // Only peeking from the list, or in a call: not in the chat.
        assert!(!got(1 << 8 | 1 << 1).here);
    }

    #[test]
    fn leaving_sends_no_state_and_calls_are_left_alone() {
        assert!(!decode(&message("ana", "c1", &[("me:3", 1)])).unwrap().unwrap().here);
        assert_eq!(decode(&field(1, &field(1, b"call"))).unwrap(), None);
        assert!(decode(&message("", "c1", &[])).is_err());
    }
}
