//! Display names for participants of the signed-in session's conversations.

use std::collections::HashSet;

use super::wire::{Fields, Value, WireResult, packet, put_bytes, put_num, raw_id, unary, uuid_string};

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

#[cfg(test)]
mod tests {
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
