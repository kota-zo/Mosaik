//! SDPs of Meta's call server (SFU) in MW messages: the plain form, and the "delta SDP" a
//! SERVER_MEDIA_UPDATE uses to announce a change (someone joins, adds video): field 16, a map
//! from m-line index to the full text of that m-section (field 1). The web client rebuilds the
//! offer itself from the server's last SDP (sections replaced or appended, the BUNDLE group
//! listing every mid, the origin version raised); so does `offer_from_delta`.
//! Ported from our Instagram call implementation (omnichat `core/igcall/sdpdelta.go`).

use super::thrift::{Struct, Value};

const MAX_DELTA_SECTIONS: i64 = 64;

/// A `SessionDescription` struct's SDP: plain (field 1), or compressed (field 4, its
/// compression version in field 3), as the call server sends to the app's sessions. One that
/// can't be read stays empty, and `MOSAIK_CALL_DUMP` (a directory) keeps its fields' shapes
/// and bytes there to study.
pub fn plain(sd: Option<&Struct>) -> String {
    let Some(s) = sd else { return String::new() };
    let text = s.string(1);
    if !text.is_empty() {
        return text;
    }
    let data = s.bytes(4);
    if data.is_empty() {
        return String::new();
    }
    let out = decompress(s.int(3), data).and_then(|b| String::from_utf8(b).ok()).filter(|t| t.starts_with("v=0"));
    if out.is_none() {
        log::warn!("call SDP: compressed ({} bytes, shape {}) not read", data.len(), shape(s));
        if let Some(dir) = std::env::var_os("MOSAIK_CALL_DUMP") {
            let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
            let base = std::path::Path::new(&dir).join(format!("sdp-{at}"));
            let _ = std::fs::write(base.with_extension("bin"), data);
            let _ = std::fs::write(base.with_extension("txt"), shape(s));
        }
    }
    out.unwrap_or_default()
}

/// The call server's compression versions, for SDPs and message bodies alike, as the Android
/// app's call engine reads them: 0 is plain zstd, 102 is zstd with a dictionary of SDP pieces
/// (ID 0x5f6bec22) built into the app; any other is unknown.
pub fn decompress(version: i64, data: &[u8]) -> Option<Vec<u8>> {
    const MAX: usize = 1 << 20;
    match version {
        0 => zstd::bulk::decompress(data, MAX).ok(),
        DICT_VERSION => zstd::bulk::Decompressor::with_dictionary(DICT_102).ok()?.decompress(data, MAX).ok(),
        _ => None,
    }
}

/// The dictionary of version 102: the Android app's (librtc.so), kept as it is for its
/// compressed SDPs and bodies to be read.
const DICT_102: &[u8] = include_bytes!("zstd-dict-102.bin");
const DICT_VERSION: i64 = 102;

/// A struct's fields as `id:type(len)`, values of numbers included (no text, no bytes).
pub fn shape(s: &Struct) -> String {
    use super::thrift::Value as V;
    s.fields
        .iter()
        .map(|(id, v)| match v {
            V::Bin(b) => format!("{id}:bin({})", b.len()),
            V::Bool(x) => format!("{id}:bool={x}"),
            V::Byte(x) => format!("{id}:i8={x}"),
            V::I16(x) => format!("{id}:i16={x}"),
            V::I32(x) => format!("{id}:i32={x}"),
            V::I64(x) => format!("{id}:i64={x}"),
            V::Double(_) => format!("{id}:f64"),
            V::List { items, .. } => format!("{id}:list({})", items.len()),
            V::Map { entries, .. } => format!("{id}:map({})", entries.len()),
            V::Struct(st) => format!("{id}:{{{}}}", shape(st)),
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Whether the SDP came compressed.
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
    // A map has no order: sections in theirs, or a second new one would come before the first.
    let mut entries: Vec<(i64, &Struct)> = update.entries(1).iter().filter_map(|(k, v)| match v {
        Value::Struct(sec) => Some((k.as_int()?, sec)),
        _ => None,
    }).collect();
    entries.sort_by_key(|e| e.0);
    for (idx, sec) in entries {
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
            // The section it replaces keeps its own ID.
            let mid = sections.get(idx as usize).and_then(|s| s.iter().find(|l| l.starts_with("a=mid:")).cloned());
            lines.insert(1, mid.unwrap_or_else(|| format!("a=mid:{idx}")));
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

    #[test]
    fn compressed_sdps_of_the_apps_sessions_are_read() {
        // An SDP compressed by version 102 (the dictionary), and by version 0 (plain zstd).
        let sdp = "v=0\r\no=- 1 2 IN IP4 127.0.0.1\r\ns=-\r\nt=0 0\r\na=group:BUNDLE 0\r\nm=audio 9 UDP/TLS/RTP/SAVPF 111\r\na=rtcp-mux\r\n";
        let with_dict = zstd::bulk::Compressor::with_dictionary(2, DICT_102).unwrap().compress(sdp.as_bytes()).unwrap();
        assert_eq!(&with_dict[5..9], &[0x22, 0xec, 0x6b, 0x5f], "names the dictionary");
        let sd = Struct::new().set(3, super::super::thrift::Value::I64(102)).set(4, super::super::thrift::Value::Bin(with_dict));
        assert_eq!(plain(Some(&sd)), sdp);
        let bare = zstd::bulk::compress(sdp.as_bytes(), 2).unwrap();
        let sd = Struct::new().set(3, super::super::thrift::Value::I64(0)).set(4, super::super::thrift::Value::Bin(bare.clone()));
        assert_eq!(plain(Some(&sd)), sdp);
        let sd = Struct::new().set(3, super::super::thrift::Value::I64(7)).set(4, super::super::thrift::Value::Bin(bare));
        assert_eq!(plain(Some(&sd)), "", "an unknown version");
        assert_eq!(plain(Some(&Struct::new().set(1, super::super::thrift::Value::str(sdp)))), sdp);
    }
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
        // Two new ones, the last given first, and one replaced that keeps its ID.
        let sec = |m: &str| Value::Struct(Struct::new().set(1, Value::str(m)));
        let remote = remote.replace("a=mid:1", "a=mid:data").replace("BUNDLE 0 1", "BUNDLE 0 data");
        let entries = vec![(Value::I32(3), sec("m=video 3")), (Value::I32(2), sec("m=video 2")), (Value::I32(1), sec("m=application 1"))];
        let out = offer_from_delta(&remote, &Struct::new().set(1, Value::Map { key: T_I32, value: T_STRUCT, entries })).unwrap();
        assert!(out.contains("a=group:BUNDLE 0 data 2 3\r\n"), "{out}");
        assert!(out.ends_with("m=application 1\r\na=mid:data\r\nm=video 2\r\na=mid:2\r\nm=video 3\r\na=mid:3\r\n"), "{out}");
    }
}
