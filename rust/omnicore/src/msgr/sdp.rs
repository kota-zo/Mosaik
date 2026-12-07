//! SDPs of Meta's call server (SFU) in MW messages: the plain form, and the "delta SDP" a
//! SERVER_MEDIA_UPDATE uses to announce a change (someone joins, adds video): field 16, a map
//! from m-line index to the full text of that m-section (field 1). The web client rebuilds the
//! offer itself from the server's last SDP (sections replaced or appended, the BUNDLE group
//! listing every mid, the origin version raised); so does `offer_from_delta`.
//! Ported from our Instagram call implementation (omnichat `core/igcall/sdpdelta.go`).

use super::thrift::{Struct, Value};

const MAX_DELTA_SECTIONS: i64 = 64;

/// A `SessionDescription` struct's plain SDP (field 1). Compressed SDPs (field 4, zstd with a
/// dictionary of Meta's native apps) aren't read: web sessions get plain ones.
pub fn plain(sd: Option<&Struct>) -> String {
    sd.map(|s| s.string(1)).unwrap_or_default()
}

/// Whether the SDP came compressed (unreadable here).
pub fn compressed(sd: Option<&Struct>) -> bool {
    sd.is_some_and(|s| s.string(1).is_empty() && !s.bytes(4).is_empty())
}

fn split(sdp: &str) -> (Vec<String>, Vec<Vec<String>>) {
    let mut session = Vec::new();
    let mut sections: Vec<Vec<String>> = Vec::new();
    for l in sdp.replace("\r\n", "\n").split('\n') {
        if l.is_empty() {
            continue;
        }
        if l.starts_with("m=") {
            sections.push(vec![l.to_string()]);
        } else if let Some(last) = sections.last_mut() {
            last.push(l.to_string());
        } else {
            session.push(l.to_string());
        }
    }
    (session, sections)
}

fn bump_origin(o: &str) -> String {
    let mut f: Vec<String> = o.split_whitespace().map(String::from).collect();
    if f.len() < 3 {
        return o.to_string();
    }
    match f[2].parse::<u64>() {
        Ok(v) => {
            f[2] = (v + 1).to_string();
            f.join(" ")
        }
        Err(_) => o.to_string(),
    }
}

/// The server's last SDP with the delta of `update` (SMU field 16) applied.
pub fn offer_from_delta(remote: &str, update: &Struct) -> Result<String, String> {
    let (session, mut sections) = split(remote);
    if session.is_empty() || sections.is_empty() {
        return Err("no server SDP to apply the delta to".into());
    }
    let mut changed = 0;
    for (k, v) in update.entries(1) {
        let (Some(idx), Value::Struct(sec)) = (k.as_int(), v) else { continue };
        let text = sec.string(1).replace("\r\n", "\n");
        let text = text.trim_end_matches('\n');
        if text.is_empty() {
            continue;
        }
        if !text.starts_with("m=") || idx < 0 || idx as usize > sections.len() || idx >= MAX_DELTA_SECTIONS {
            return Err(format!("unusable delta m-section {idx}"));
        }
        let mut lines: Vec<String> = text.split('\n').map(String::from).collect();
        if !lines.iter().any(|l| l.starts_with("a=mid:")) {
            lines.insert(1, format!("a=mid:{idx}"));
        }
        if idx as usize == sections.len() {
            sections.push(lines);
        } else {
            sections[idx as usize] = lines;
        }
        changed += 1;
    }
    if changed == 0 {
        return Err("delta SDP without m-sections".into());
    }
    let mids: Vec<String> = sections.iter().filter_map(|s| s.iter().find_map(|l| l.strip_prefix("a=mid:").map(|m| m.trim().to_string()))).collect();
    let mut out: Vec<String> = session
        .into_iter()
        .map(|l| {
            if l.starts_with("o=") {
                bump_origin(&l)
            } else if l.starts_with("a=group:BUNDLE") {
                format!("a=group:BUNDLE {}", mids.join(" "))
            } else {
                l
            }
        })
        .collect();
    for s in sections {
        out.extend(s);
    }
    Ok(out.join("\r\n") + "\r\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::msgr::thrift::T_I32;
    use crate::msgr::thrift::T_STRUCT;

    #[test]
    fn a_delta_adds_a_section_and_lists_it() {
        let remote = "v=0\r\no=- 5 2 IN IP4 0.0.0.0\r\ns=-\r\na=group:BUNDLE 0 1\r\nm=audio 9 UDP/TLS/RTP/SAVPF 111\r\na=mid:0\r\nm=application 9 UDP/DTLS/SCTP webrtc-datachannel\r\na=mid:1\r\n";
        let sec = Struct::new().set(1, Value::str("m=audio 9 UDP/TLS/RTP/SAVPF 111\r\na=sendonly\r\n"));
        let update = Struct::new().set(1, Value::Map { key: T_I32, value: T_STRUCT, entries: vec![(Value::I32(2), Value::Struct(sec))] });
        let out = offer_from_delta(remote, &update).unwrap();
        assert!(out.contains("o=- 5 3 IN IP4"));
        assert!(out.contains("a=group:BUNDLE 0 1 2\r\n"));
        assert!(out.ends_with("m=audio 9 UDP/TLS/RTP/SAVPF 111\r\na=mid:2\r\na=sendonly\r\n"));
    }
}
