//! Display names for participants of the signed-in session's conversations.

use std::collections::HashSet;

use super::wire::{Fields, Value, WireResult, bytes, number, packet, put_bytes, put_num, raw_id, unary, uuid_string};

#[derive(Clone)]
pub(crate) struct PublicName {
    pub id: String,
    pub name: String,
    pub avatar: String,
    /// The Snapchat username (empty when the profile didn't carry one).
    pub username: String,
}

fn bitmoji_url(info: &[u8]) -> Option<String> {
    let mut avatar_id: Option<&str> = None;
    let mut selfie_id: Option<&str> = None;
    for item in Fields::new(info) {
        if let Ok((tag, Value::Bytes(value))) = item
            && let Ok(s) = str::from_utf8(value) {
                let s = s.trim();
                if s.is_empty() || !s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') {
                    continue;
                }
                match tag {
                    1 => avatar_id = Some(s),
                    2 => selfie_id = Some(s),
                    _ => {}
                }
            }
    }
    let avatar = avatar_id?;
    if let Some(selfie) = selfie_id {
        Some(format!("https://cf-st.sc-cdn.net/3d/render/{selfie}-{avatar}-v1.webp"))
    } else {
        Some(format!("https://sdk.bitmoji.com/render/panel/10226021-{avatar}-v1.webp?transparent=1&palette=1"))
    }
}

/// Atlas receives each participant UUID as 16 raw bytes, unlike MessagingCore's UUID wrapper.
pub(crate) fn public_info_request(ids: &[&str]) -> WireResult<Vec<u8>> {
    if ids.is_empty() {
        return Err("no participants requested");
    }
    let mut message = Vec::new();
    let mut seen = HashSet::new();
    for id in ids {
        let raw = raw_id(id)?;
        if seen.insert(raw) {
            put_bytes(&mut message, 1, &raw);
        }
    }
    put_num(&mut message, 2, 1); // Public profile requested for a chat participant.
    packet(message)
}

pub(crate) fn public_info_response(grpc_web: &[u8], requested: &[&str]) -> WireResult<Vec<PublicName>> {
    let mut wanted: HashSet<[u8; 16]> = requested.iter().map(|id| raw_id(id)).collect::<WireResult<_>>()?;
    let mut names = Vec::new();
    for field in Fields::new(unary(grpc_web)?) {
        let (tag, profile) = field?;
        if tag != 1 {
            continue;
        }
        let Value::Bytes(data) = profile else {
            return Err("invalid public profile");
        };
        let mut raw = None;
        let (mut username, mut display, mut current) = (None, None, None);
        let mut avatar = String::new();
        for item in Fields::new(data) {
            match item? {
                (1, Value::Bytes(id)) if raw.is_none() => {
                    raw = Some(<[u8; 16]>::try_from(id).map_err(|_| "invalid participant UUID")?);
                }
                (1, _) => return Err("ambiguous participant UUID"),
                (tag @ (2 | 3 | 7), Value::Bytes(value)) => {
                    let text = str::from_utf8(value).map_err(|_| "invalid public name")?.trim();
                    let slot = match tag {
                        2 => &mut username,
                        3 => &mut display,
                        _ => &mut current,
                    };
                    *slot = (!text.is_empty()).then_some(text);
                }
                (8, Value::Bytes(info)) => {
                    if let Some(url) = bitmoji_url(info) {
                        avatar = url;
                    }
                }
                _ => {}
            }
        }
        let Some(raw) = raw else { continue };
        if let Some(name) = display.or(current).or(username)
            && wanted.remove(&raw)
                && let Some(id) = uuid_string(&raw) {
                    names.push(PublicName {
                        id,
                        name: name.to_owned(),
                        avatar,
                        username: username.unwrap_or_default().to_owned(),
                    });
                }
    }
    Ok(names)
}

/// The account's friends in an answer to `SyncFriendData`: `1: {2: [{1: user ID, 2: username,
/// 3: name, 4: link, 10: Bitmoji, 11: its picture}]}`. Only link 2, a friend: the others are
/// requests, people followed, blocked or removed.
pub(crate) fn friends(grpc_web: &[u8]) -> WireResult<Vec<PublicName>> {
    const FRIEND: i64 = 2;
    let list = bytes(unary(grpc_web)?, 1)?.ok_or("missing Snapchat friend list")?;
    let mut out = Vec::new();
    for field in Fields::new(list) {
        let (2, Value::Bytes(friend)) = field? else { continue };
        if number(friend, 4)? != Some(FRIEND) {
            continue;
        }
        let Some(id) = bytes(friend, 1)?.and_then(super::fidelius::user_id).and_then(|id| uuid_string(&id)) else { continue };
        let text = |tag| bytes(friend, tag).ok().flatten().and_then(|b| str::from_utf8(b).ok()).map(str::trim).unwrap_or_default();
        let (username, name) = (text(2), text(3));
        if username.is_empty() && name.is_empty() {
            continue;
        }
        let mut bitmoji = Vec::new();
        put_bytes(&mut bitmoji, 1, text(10).as_bytes());
        put_bytes(&mut bitmoji, 2, text(11).as_bytes());
        out.push(PublicName {
            id,
            name: if name.is_empty() { username } else { name }.to_owned(),
            avatar: bitmoji_url(&bitmoji).unwrap_or_default(),
            username: username.to_owned(),
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_friends_are_listed_with_their_name_or_username() {
        let person = |last: u8, username: &str, name: &str, link: u64| {
            let mut half = vec![1 << 3 | 1, 0, 0, 0, 0, 0, 0, 0, 0, 2 << 3 | 1, last];
            half.extend([0; 7]);
            let mut out = Vec::new();
            super::put_bytes(&mut out, 1, &half);
            super::put_bytes(&mut out, 2, username.as_bytes());
            super::put_bytes(&mut out, 3, name.as_bytes());
            super::put_num(&mut out, 4, link);
            super::put_bytes(&mut out, 10, b"100_1");
            out
        };
        let mut list = Vec::new();
        for p in [person(1, "ana.b", "Ana", 2), person(2, "bob", "", 2), person(3, "asked", "Asked", 3), person(4, "blocked", "B", 5)] {
            super::put_bytes(&mut list, 2, &p);
        }
        let mut answer = Vec::new();
        super::put_bytes(&mut answer, 1, &list);
        let mut raw = super::packet(answer).unwrap();
        raw.extend_from_slice(b"\x80\0\0\0\x10grpc-status: 0\r\n");
        let friends = super::friends(&raw).unwrap();
        let seen: Vec<_> = friends.iter().map(|f| (f.id.as_str(), f.name.as_str(), f.username.as_str())).collect();
        assert_eq!(seen, [("00000000-0000-0000-0000-000000000001", "Ana", "ana.b"), ("00000000-0000-0000-0000-000000000002", "bob", "bob")]);
        assert!(friends[0].avatar.contains("100_1"));
    }

    use super::*;

    #[test]
    fn returns_only_requested_participants_and_prefers_display_name() {
        let ids = [
            "12345678-1234-1234-1234-123456789abc",
            "87654321-4321-4321-4321-abcdef123456",
        ];
        let mut profiles = Vec::new();
        for id in ids {
            let mut profile = Vec::new();
            put_bytes(&mut profile, 1, &raw_id(id).unwrap());
            put_bytes(&mut profile, 2, b"handle");
            put_bytes(&mut profile, 3, b"Display name");
            put_bytes(&mut profiles, 1, &profile);
        }
        let mut res = packet(profiles).unwrap();
        let mut trailer = packet(b"grpc-status: 0\r\n".to_vec()).unwrap();
        trailer[0] = 0x80;
        res.extend(trailer);
        let actual = public_info_response(&res, &ids[..1]).unwrap();
        assert_eq!(actual.len(), 1);
        assert_eq!(actual[0].id, ids[0]);
        assert_eq!(actual[0].name, "Display name");
        assert_eq!(
            public_info_request(&[ids[0], ids[0]]).unwrap(),
            public_info_request(&ids[..1]).unwrap()
        );
    }
}
