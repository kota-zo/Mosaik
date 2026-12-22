//! The engine's JSON, cut down to what an agent reads: fewer tokens, the same facts.

use serde_json::{Map, Value, json};

pub fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// "2026-12-16 14:03 UTC".
pub fn time(ms: i64) -> String {
    if ms <= 0 {
        return String::new();
    }
    let secs = ms.div_euclid(1000);
    let (days, rest) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Civil date from days since 1970 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02} UTC", rest / 3600, rest % 3600 / 60)
}

/// Drops nulls, empty strings, false and empty arrays: what's left is what matters.
fn prune(v: &Value) -> Value {
    match v {
        Value::Object(o) => {
            let mut out = Map::new();
            for (k, v) in o {
                let v = prune(v);
                let empty = matches!(&v, Value::Null | Value::Bool(false)) || v.as_str() == Some("") || v.as_array().is_some_and(Vec::is_empty) || v.as_object().is_some_and(Map::is_empty);
                if !empty {
                    out.insert(k.clone(), v);
                }
            }
            Value::Object(out)
        }
        Value::Array(a) => Value::Array(a.iter().map(prune).collect()),
        v => v.clone(),
    }
}

/// Compact JSON for the agent.
pub fn compact(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        v => serde_json::to_string(&prune(v)).unwrap_or_default(),
    }
}

/// A chat, as list_chats gives it.
pub fn chat(r: &Value) -> Value {
    let unread = r["unread"].as_i64().unwrap_or(0);
    json!({
        "chat_id": r["id"],
        "name": r["name"],
        "network": r["network"],
        "account": r["login_id"],
        "kind": if r["is_dm"] == true { "direct" } else { "group" },
        "unread": if unread > 0 { json!(unread) } else if r["marked_unread"] == true { json!("marked") } else { Value::Null },
        "mentions": r.get("mention_unread"),
        "last": time(r["last_ts"].as_i64().unwrap_or(0)),
        "preview": r.get("preview").map(|p| if r["preview_mine"] == true { json!(format!("You: {}", p.as_str().unwrap_or(""))) } else { p.clone() }),
        "muted": r["muted"], "pinned": r["pinned"], "archived": r["archived"],
        "request": r["request"],
        "server": r.get("server").or(r.get("community")),
        // Slack: what slack_channels, slack_join_channel and slack_create_channel take.
        "workspace": if r["network"] == "slack" { r.get("community_id").cloned().unwrap_or_default() } else { Value::Null },
    })
}

/// The messages of an engine timeline answer (an array, or {events: [...]}).
pub fn timeline(v: &Value) -> Vec<Value> {
    v.as_array().or_else(|| v["events"].as_array()).or_else(|| v["messages"].as_array()).cloned().unwrap_or_default()
}

/// A message, as read_messages gives it.
pub fn message(m: &Value) -> Value {
    let c = &m["content"];
    let kind = c["msgtype"].as_str().unwrap_or(if m["type"] == "m.sticker" { "m.sticker" } else { "" });
    let body = c["body"].as_str().unwrap_or_default();
    let (text, media) = match kind {
        "m.text" | "m.notice" | "m.emote" | "" => (body.to_string(), Value::Null),
        k => {
            let what = k.trim_start_matches("m.");
            let info = &c["info"];
            let mut media = json!({ "type": what, "name": c.get("filename").or(c.get("body")), "uri": c.get("url"), "mime": info.get("mimetype") });
            if let Some(d) = info["duration"].as_i64().filter(|d| *d > 0) {
                media["seconds"] = json!((d as f64 / 100.0).round() / 10.0);
            }
            if c.get("org.matrix.msc3245.voice").is_some() {
                media["voice_note"] = json!(true);
            }
            if let (Some(w), Some(h)) = (info["w"].as_i64(), info["h"].as_i64()) {
                media["size"] = json!(format!("{w}x{h}"));
            }
            if what == "location" {
                // "geo:48.85,2.35" → its coordinates.
                let geo = c["geo_uri"].as_str().unwrap_or_default().trim_start_matches("geo:");
                let mut it = geo.split([',', ';']).map(|x| x.parse::<f64>().ok());
                if let (Some(Some(lat)), Some(Some(lon))) = (it.next(), it.next()) {
                    media["lat"] = json!(lat);
                    media["lon"] = json!(lon);
                }
                media["name"] = json!(body);
            }
            (c["caption"].as_str().unwrap_or_default().to_string(), media)
        }
    };
    let reply = &c["m.relates_to"]["m.in_reply_to"]["event_id"];
    json!({
        "id": m["id"],
        "from": if m["mine"] == true { json!("me") } else { not_me(&m["sender_name"]) },
        "from_id": if m["mine"] == true { Value::Null } else { m["sender"].clone() },
        "time": time(m["ts"].as_i64().unwrap_or(0)),
        "ts": m["ts"],
        "text": if m["redacted"] == true { json!("(deleted)") } else { json!(text) },
        "media": media,
        "poll": if m["type"] == "org.matrix.msc3381.poll.start" { c["org.matrix.msc3381.poll.start"]["question"]["body"].clone() } else { Value::Null },
        "reply_to": reply,
        "edited": m["edited"],
        "reactions": m.get("reactions"),
        "status": if m["mine"] == true { m.get("status").cloned().unwrap_or(Value::Null) } else { Value::Null },
        "read": m.get("read"),
        "shared": shared(c),
    })
}

/// What a link points at: an Instagram reel, post, story or profile, a TikTok, a YouTube short, or a link.
fn link_kind(url: &str) -> &'static str {
    let u = url.to_ascii_lowercase();
    let path = u.split_once("instagram.com/").map(|(_, p)| p);
    match path {
        Some(p) if p.starts_with("reel/") || p.starts_with("reels/") => "reel",
        Some(p) if p.starts_with("p/") => "post",
        Some(p) if p.starts_with("stories/") => "story",
        Some(p) if !p.is_empty() && !p.starts_with("share/") => "profile",
        Some(_) => "link",
        None if u.contains("tiktok.com") => "tiktok",
        None if u.contains("youtube.com/shorts") => "short",
        None => "link",
    }
}

/// What a message shares (a reel, post, story, profile or link sent in a DM): its kind and
/// address, the card's title and caption. Null when it shares nothing.
pub fn shared(c: &Value) -> Value {
    let card = &c["com.omnichat.ig_share"];
    let preview = &c["com.beeper.linkpreviews"][0];
    if card.is_object() {
        return json!({
            "kind": card["kind"], "url": card["url"], "network": "instagram",
            "title": preview.get("og:title"), "caption": preview.get("og:description"),
        });
    }
    if !preview.is_object() {
        // A link without its card (not fetched yet): the first web address in the text.
        let body = c["body"].as_str().unwrap_or_default();
        if let Some(url) = body.split_whitespace().find(|w| w.starts_with("https://") || w.starts_with("http://")) {
            return json!({ "kind": link_kind(url), "url": url });
        }
        return Value::Null;
    }
    {
        let url = preview["matched_url"].as_str().or(preview["og:url"].as_str()).unwrap_or_default();
        let kind = link_kind(url);
        json!({ "kind": kind, "url": url, "title": preview.get("og:title"), "caption": preview.get("og:description") })
    }
}

/// A search hit.
pub fn hit(h: &Value) -> Value {
    json!({
        "chat_id": h["room_id"], "chat": h["room_name"], "network": h["network"], "message_id": h["event_id"],
        "from": if h["mine"] == true { json!("me") } else { not_me(&h["sender_name"]) }, "time": time(h["ts"].as_i64().unwrap_or(0)), "ts": h["ts"],
        // The engine marks the words found with \u{2} … \u{3}: shown as **bold**.
        "text": h.get("snippet").filter(|s| s.as_str().is_some_and(|s| !s.is_empty())).unwrap_or(&h["body"]).as_str().map(|t| t.replace(['\u{2}', '\u{3}'], "**")),
    })
}

/// Base64 (standard or URL-safe, padding optional, spaces ignored) to bytes.
pub fn unbase64(s: &str) -> Option<Vec<u8>> {
    let val = |c: u8| -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => return None,
        } as u32)
    };
    let s = s.split_once("base64,").map_or(s, |(_, b)| b);
    let clean: Vec<u8> = s.bytes().filter(|c| !c.is_ascii_whitespace() && *c != b'=').collect();
    let mut out = Vec::with_capacity(clean.len() * 3 / 4);
    for chunk in clean.chunks(4) {
        let mut n = 0u32;
        for (i, &c) in chunk.iter().enumerate() {
            n |= val(c)? << (18 - 6 * i);
        }
        let bytes = [(n >> 16) as u8, (n >> 8) as u8, n as u8];
        match chunk.len() {
            4 => out.extend_from_slice(&bytes),
            3 => out.extend_from_slice(&bytes[..2]),
            2 => out.push(bytes[0]),
            _ => return None,
        }
    }
    Some(out)
}

pub fn base64(bytes: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for c in bytes.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if c.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if c.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::shared;
    use serde_json::json;

    #[test]
    fn time_is_civil() {
        assert_eq!(super::time(0), "");
        assert_eq!(super::time(1_796_757_436_000), "2026-12-08 19:17 UTC");
        assert_eq!(super::time(951_782_400_000), "2000-02-29 00:00 UTC");
    }

    #[test]
    fn slack_chats_say_their_workspace() {
        let r = json!({ "id": "!a", "name": "general", "network": "slack", "server": "Acme", "community_id": "slack:T1" });
        assert_eq!(super::chat(&r)["workspace"], "slack:T1");
        let r = json!({ "id": "!b", "name": "general", "network": "discord", "server": "Guild", "community_id": "discord:9" });
        assert!(super::chat(&r)["workspace"].is_null());
    }

    #[test]
    fn base64_pads() {
        assert_eq!(super::base64(b"Ma"), "TWE=");
        assert_eq!(super::base64(b"Man"), "TWFu");
    }

    #[test]
    fn base64_back() {
        for n in 0..10 {
            let b: Vec<u8> = (0..n).map(|i| (i * 37 + 5) as u8).collect();
            assert_eq!(super::unbase64(&super::base64(&b)).unwrap(), b);
        }
        assert_eq!(super::unbase64("data:image/png;base64,aGk=").unwrap(), b"hi");
        assert!(super::unbase64("a$b").is_none());
    }

    #[test]
    fn shares() {
        let reel = json!({ "body": "https://www.instagram.com/reel/AAA/", "com.omnichat.ig_share": { "kind": "reel", "code": "AAA", "url": "https://www.instagram.com/reel/AAA/" },
            "com.beeper.linkpreviews": [{ "og:title": "Ana", "og:description": "a cat" }] });
        assert_eq!(shared(&reel), json!({ "kind": "reel", "url": "https://www.instagram.com/reel/AAA/", "network": "instagram", "title": "Ana", "caption": "a cat" }));
        let tt = json!({ "body": "x", "com.beeper.linkpreviews": [{ "matched_url": "https://www.tiktok.com/@a/video/1" }] });
        assert_eq!(shared(&tt)["kind"], "tiktok");
        assert!(shared(&json!({ "body": "hi" })).is_null());
        assert_eq!(shared(&json!({ "body": "regarde https://www.instagram.com/reel/XYZ/?igsh=1" }))["kind"], "reel");
        assert_eq!(shared(&json!({ "body": "https://instagram.com/p/XYZ/" }))["kind"], "post");
    }
}

/// Someone else's name, never "me" (which marks the user's own messages, left unwrapped).
fn not_me(name: &Value) -> Value {
    match name.as_str() {
        Some(n) if n.trim().eq_ignore_ascii_case("me") => json!(format!("\"{n}\"")),
        _ => name.clone(),
    }
}

/// The engine's network list as mosaik-mcp shows it: its sign-in texts were written for the
/// phone app ("keeps the session on this phone"); here the session stays on this computer.
pub fn for_computer(networks: String) -> String {
    networks.replace("keeps the session on this phone", "keeps the session on this computer")
}

#[cfg(test)]
mod computer_tests {
    #[test]
    fn sign_in_texts_say_computer() {
        let n = super::for_computer(r#"[{"description":"Log in on LinkedIn's own page; Mosaik keeps the session on this phone."},{"description":"Scan the code with WhatsApp on another phone"}]"#.into());
        assert!(n.contains("keeps the session on this computer") && !n.contains("session on this phone"));
        assert!(n.contains("WhatsApp on another phone"), "the user's phone stays a phone");
    }
}
