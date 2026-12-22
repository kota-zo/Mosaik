//! Snapchat's terms of service, as Snapchat Web asks for them: the version in force comes with
//! its configuration, the version the account accepted with its core data. An account behind
//! says so in Mosaik, which shows Snapchat's own text; it is accepted only when the user presses
//! the button for it.
use super::wire::{self, Fields, WireResult};

const CONFIG: &str = "TOS_METADATA_LIST";
/// The core data's key for the last version accepted.
const ACCEPTED: &[u8] = b"32";
/// Where Snapchat publishes the texts (public pages, one per language).
const TEXTS: &str = "https://cf-st.sc-cdn.net/";
/// The texts are a page or less.
const MAX_TEXT: usize = 256 * 1024;

/// A version of the terms in force.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub(super) struct Terms {
    pub version: i64,
    /// Its text, less the language ("…/tos_short_html_22-").
    pub text: String,
}

fn field(out: &mut Vec<u8>, tag: u32, body: &[u8]) {
    for mut v in [u64::from(tag << 3 | 2), body.len() as u64] {
        while v >= 0x80 {
            out.push(v as u8 | 0x80);
            v >>= 7;
        }
        out.push(v as u8);
    }
    out.extend_from_slice(body);
}

fn framed(body: &[u8]) -> Vec<u8> {
    let mut out = vec![0];
    out.extend_from_slice(&(body.len() as u32).to_be_bytes());
    out.extend_from_slice(body);
    out
}

/// `DeltaForce/DeltaSync` for the account's core data.
pub(super) fn core_data_request() -> Vec<u8> {
    let (mut group, mut body) = (Vec::new(), Vec::new());
    field(&mut group, 1, b"CoreData");
    field(&mut body, 1, &group);
    framed(&body)
}

/// `CircumstancesService/targetingQuery` for that one setting (no namespace, its name).
pub(super) fn config_request() -> Vec<u8> {
    let mut body = vec![0x12, 0];
    field(&mut body, 34, CONFIG.as_bytes());
    framed(&body)
}

/// `AtlasGw/AcceptTermsOfUse` for `version`.
pub(super) fn accept_request(version: i64) -> Option<Vec<u8>> {
    let mut v = u32::try_from(version).ok().filter(|v| *v > 0 && *v < 1 << 20)?;
    let mut body = vec![0x08];
    while v >= 0x80 {
        body.push(v as u8 | 0x80);
        v >>= 7;
    }
    body.push(v as u8);
    Some(framed(&body))
}

/// The data frames of a gRPC-Web answer.
fn frames(mut data: &[u8]) -> WireResult<Vec<&[u8]>> {
    let mut out = Vec::new();
    while !data.is_empty() {
        let (kind, body) = wire::frame(&mut data)?;
        if kind & 0x80 == 0 {
            out.push(body);
        }
    }
    Ok(out)
}

fn all(data: &[u8], tag: u32) -> WireResult<Vec<&[u8]>> {
    let mut out = Vec::new();
    for f in Fields::new(data) {
        let (n, v) = f?;
        if n == tag {
            out.push(v.bytes()?);
        }
    }
    Ok(out)
}

/// The version the account accepted last, or None when the answer doesn't say.
pub(super) fn accepted(raw: &[u8]) -> WireResult<Option<i64>> {
    for page in frames(raw)? {
        let Some(page) = wire::bytes(page, 1)? else { continue };
        for change in all(page, 2)? {
            let Some(item) = wire::bytes(change, 1)? else { continue };
            for property in all(item, 2)? {
                if wire::bytes(property, 1)? == Some(ACCEPTED) {
                    // A signed (zigzag) number.
                    let v = wire::number(wire::bytes(property, 2)?.unwrap_or_default(), 2)?;
                    return Ok(v.map(|v| (v >> 1) ^ -(v & 1)));
                }
            }
        }
    }
    Ok(None)
}

/// The latest version in force, or None.
pub(super) fn in_force(raw: &[u8]) -> WireResult<Option<Terms>> {
    let mut best: Option<Terms> = None;
    for answer in frames(raw)? {
        for config in all(answer, 1)? {
            if wire::bytes(config, 1)? != Some(CONFIG.as_bytes()) {
                continue;
            }
            let any = wire::bytes(config, 2)?.map(|v| wire::bytes(v, 6)).transpose()?.flatten().unwrap_or_default();
            for t in all(wire::bytes(any, 2)?.unwrap_or_default(), 1)? {
                let version = wire::number(t, 1)?.unwrap_or_default();
                let active = wire::number(t, 3)?.unwrap_or_default() == 1;
                let text = std::str::from_utf8(wire::bytes(t, 4)?.unwrap_or_default()).unwrap_or_default();
                if active && version > 0 && text.starts_with(TEXTS) && best.as_ref().is_none_or(|b| b.version < version) {
                    best = Some(Terms { version, text: text.to_owned() });
                }
            }
        }
    }
    Ok(best)
}

/// The text's address in the app's language, then in English.
pub(super) fn addresses(text: &str, language: &str) -> Vec<String> {
    let region = match language.split(['-', '_']).next().unwrap_or("") {
        "fr" => "fr_FR",
        "de" => "de_DE",
        "es" => "es_ES",
        "it" => "it_IT",
        "pt" => "pt_BR",
        _ => "en_US",
    };
    let mut out = vec![format!("{text}{region}")];
    if region != "en_US" {
        out.push(format!("{text}en_US"));
    }
    out
}

/// What the page says, as plain text (paragraphs, "• " before a list's lines), and its first
/// link to Snap's own site: the terms in full. Nothing of the page itself is ever run or shown.
pub(super) fn plain(html: &[u8]) -> Option<(String, String)> {
    let html = std::str::from_utf8(html.get(..html.len().min(MAX_TEXT))?).ok()?;
    let (mut out, mut link, mut rest, mut hidden) = (String::new(), String::new(), html, false);
    while let Some(at) = rest.find('<') {
        if !hidden {
            out.push_str(&rest[..at]);
        }
        let Some(end) = rest[at..].find('>') else { break };
        let tag = &rest[at + 1..at + end];
        rest = &rest[at + end + 1..];
        let name = tag.split(|c: char| c.is_whitespace()).next().unwrap_or("").to_ascii_lowercase();
        match name.trim_end_matches('/') {
            "style" | "script" | "head" | "title" => hidden = true,
            "/style" | "/script" | "/title" => (),
            "/head" | "body" => hidden = false,
            "p" | "/p" | "ul" | "/ul" | "br" | "div" | "/div" | "h1" | "/h1" | "h2" | "/h2" => out.push('\u{1}'),
            "li" => out.push_str("\u{2}• "),
            "a" if link.is_empty() => {
                let href = tag.split("href=").nth(1).and_then(|h| h.get(1..)).and_then(|h| h.split(['"', '\'']).next()).unwrap_or("");
                let host = href.strip_prefix("https://").and_then(|h| h.split(['/', '?', '#']).next()).unwrap_or("");
                if matches!(host, "snap.com" | "www.snap.com" | "values.snap.com" | "www.snapchat.com") {
                    link = href.to_owned();
                }
            }
            _ => (),
        }
    }
    let mut text = String::new();
    for part in out.split_inclusive(['\u{1}', '\u{2}']) {
        let line = part.trim_end_matches(['\u{1}', '\u{2}']).split_whitespace().collect::<Vec<_>>().join(" ");
        let line = line.replace("&nbsp;", " ").replace("&quot;", "\"").replace("&#39;", "'").replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&");
        if line.is_empty() || line == "•" {
            continue;
        }
        if !text.is_empty() {
            text.push_str(if line.starts_with("• ") { "\n" } else { "\n\n" });
        }
        text.push_str(&line);
    }
    (!text.is_empty()).then_some((text, link))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(parts: &[(u32, &[u8])]) -> Vec<u8> {
        let mut out = Vec::new();
        parts.iter().for_each(|(t, b)| field(&mut out, *t, b));
        out
    }

    /// The requests as Snapchat Web sends them (captured).
    #[test]
    fn requests() {
        assert_eq!(core_data_request(), b"\0\0\0\0\x0c\x0a\x0a\x0a\x08CoreData");
        assert_eq!(config_request(), b"\0\0\0\0\x16\x12\x00\x92\x02\x11TOS_METADATA_LIST");
        assert_eq!(accept_request(22).unwrap(), b"\0\0\0\0\x02\x08\x16");
        assert_eq!(accept_request(300).unwrap(), b"\0\0\0\0\x03\x08\xac\x02");
        assert!(accept_request(0).is_none() && accept_request(-1).is_none());
    }

    #[test]
    fn version_accepted() {
        let item = msg(&[(1, b"key"), (2, &msg(&[(1, b"28"), (2, &[0x10, 0])])), (2, &msg(&[(1, b"32"), (2, &[0x10, 44])]))]);
        let page = msg(&[(1, &msg(&[(2, &msg(&[(1, &item)]))]))]);
        let mut raw = framed(&msg(&[(3, b"")]));
        raw.extend(framed(&page));
        raw.extend(b"\x80\0\0\0\x0fgrpc-status: 0\n");
        assert_eq!(accepted(&raw), Ok(Some(22)));
        assert_eq!(accepted(&framed(&msg(&[(3, b"")]))), Ok(None));
        assert!(accepted(b"\0\0\0\0\x09abc").is_err());
    }

    #[test]
    fn version_in_force() {
        let t = |v: u8, active: bool, url: &str| {
            let mut m = vec![0x08, v, 0x10, 1];
            if active {
                m.extend([0x18, 1]);
            }
            field(&mut m, 4, url.as_bytes());
            m
        };
        let answer = |list: &[Vec<u8>]| {
            let list: Vec<(u32, &[u8])> = list.iter().map(|t| (1, t.as_slice())).collect();
            let any = msg(&[(1, b"type.googleapis.com/snapchat.activation.cof.TosMetadataList"), (2, &msg(&list))]);
            framed(&msg(&[(1, &msg(&[(1, b"OTHER"), (2, b"")])), (1, &msg(&[(1, CONFIG.as_bytes()), (2, &msg(&[(6, &any)]))]))]))
        };
        let url = "https://cf-st.sc-cdn.net/bhpc/tos_html/tos_short_html_22-";
        let raw = answer(&[t(21, false, url), t(22, true, url), t(20, true, url)]);
        assert_eq!(in_force(&raw), Ok(Some(Terms { version: 22, text: url.into() })));
        // Not in force yet, or a text that isn't on Snapchat's site: nothing to accept.
        assert_eq!(in_force(&answer(&[t(23, false, url)])), Ok(None));
        assert_eq!(in_force(&answer(&[t(23, true, "https://example.com/")])), Ok(None));
    }

    #[test]
    fn text_of_the_page() {
        let html = r#"<!DOCTYPE html> <head> <style> a { color: red } </style></head><html> <body> <p>We've updated our
            <a href="https://www.snap.com/terms">Terms of Service</a>.</p> <ul> <li>One &amp; two</li> <li>Three</li> </ul> <br>
            <p>Press &quot;Agree&quot;.</p><script>alert(1)</script></body></html>"#;
        let (text, link) = plain(html.as_bytes()).unwrap();
        assert!(text.starts_with("We've updated our Terms of Service.\n• One & two\n• Three\n\nPress \"Agree\"."), "{text}");
        assert!(!text.contains("alert") && !text.contains("color"), "{text}");
        assert_eq!(link, "https://www.snap.com/terms");
        assert_eq!(plain(br#"<p>x <a href="https://evil.example/">y</a></p>"#).unwrap().1, "");
        assert!(plain(b"<head><style>x</style></head>").is_none());
    }

    #[test]
    fn languages() {
        assert_eq!(addresses("t-", "fr"), ["t-fr_FR", "t-en_US"]);
        assert_eq!(addresses("t-", "en-GB"), ["t-en_US"]);
    }
}
