//! Extra Privacy's protections that work on text and files: links without their tracking
//! parameters, sign-in pages' trackers, link pictures from other servers, and photos without
//! their place, device and date. Here, in the engine, so that the plan is checked where the
//! work is done (engine_paid.rs), not in the app's Kotlin.

const ANYWHERE: &[&str] = &[
    "fbclid", "gclid", "gclsrc", "dclid", "gbraid", "wbraid", "msclkid", "twclid", "ttclid", "yclid", "igshid", "igsh", "igsi",
    "mc_cid", "mc_eid", "mkt_tok", "_hsenc", "_hsmi", "vero_id", "vero_conv", "oly_anon_id", "oly_enc_id", "wickedid", "rb_clickid",
    "s_cid", "ml_subscriber", "ml_subscriber_hash", "_openstat", "ref_src", "ref_url", "__twitter_impression", "srsltid", "sc_cid",
    "sccid", "share_id", "sender_device", "sender_web_id", "is_from_webapp", "share_app_id", "share_link_id", "share_item_id",
    "u_code", "ugc_open_id", "_branch_match_id", "_branch_referrer", "spm", "trk", "trkcampaign", "cmpid", "guccounter",
    "guce_referrer", "guce_referrer_sig",
];

/// Parameters that only track on one site. A key ending with "." is a site under any domain
/// ("amazon." for amazon.fr, amazon.co.uk…).
const ON_SITE: &[(&str, &[&str])] = &[
    ("youtube.com", &["si", "feature", "pp", "kw"]),
    ("youtu.be", &["si", "feature"]),
    ("music.youtube.com", &["si", "feature"]),
    ("spotify.com", &["si", "context", "nd", "pi", "_branch"]),
    ("twitter.com", &["s", "t"]),
    ("x.com", &["s", "t"]),
    ("instagram.com", &["igsh", "igshid", "utm_source", "img_index_ref", "hl", "ig_rid"]),
    ("tiktok.com", &["_r", "_t", "_d", "checksum", "sec_uid", "tt_from", "enter_method", "web_id"]),
    ("facebook.com", &["mibextid", "rdid", "share_url", "ref", "refsrc", "__tn__", "__cft__[0]", "hc_ref", "eid", "paipv", "acontext"]),
    ("amazon.", &["ref", "ref_", "tag", "pd_rd_r", "pd_rd_w", "pd_rd_wg", "pf_rd_p", "pf_rd_r", "linkCode", "qid", "sr", "crid", "sprefix", "psc", "content-id"]),
    ("reddit.com", &["share_id", "rdt", "ref", "ref_source"]),
    ("linkedin.com", &["trackingId", "lipi", "refId"]),
    ("google.", &["ved", "ei", "gs_lcrp", "gs_lp", "sca_esv", "sca_upv", "sclient", "oq", "aqs", "sourceid", "uact"]),
    ("snapchat.com", &["share_id", "locale", "sid", "web_client_id"]),
    ("threads.net", &["xmt", "igshid"]),
    ("threads.com", &["xmt", "igshid"]),
];

const TRACKERS: &[&str] = &[
    "google-analytics.com", "googletagmanager.com", "analytics.google.com", "doubleclick.net", "googleadservices.com", "googlesyndication.com",
    "tr.snapchat.com", "sc-analytics.appspot.com", "tr-shadow.snapchat.com", "analytics.twitter.com", "ads-twitter.com", "analytics.tiktok.com",
    "bat.bing.com", "clarity.ms", "hotjar.com", "sentry.io", "segment.io", "segment.com", "amplitude.com", "mixpanel.com", "branch.io", "app.link",
    "fullstory.com", "newrelic.com", "nr-data.net", "bugsnag.com", "scorecardresearch.com", "adsrvr.org", "criteo.com",
];

const NETWORKS_OWN: &[&str] = &["cdninstagram.com", "fbcdn.net", "whatsapp.net", "discordapp.com", "discordapp.net", "sc-cdn.net", "telegram.org"];

fn starts_http(s: &str) -> Option<usize> {
    let l = s.get(..8).unwrap_or(s).to_ascii_lowercase();
    if l.starts_with("https://") {
        Some(8)
    } else if l.starts_with("http://") {
        Some(7)
    } else {
        None
    }
}

/// `+` and `%xx` decoded, as a form's value.
fn form_decode(s: &str) -> String {
    let plus = s.replace('+', " ");
    percent_encoding::percent_decode_str(&plus).decode_utf8_lossy().into_owned()
}

fn host_of(url: &str) -> String {
    let after = url.split_once("://").map(|(_, r)| r).unwrap_or(url);
    let h = after.split('/').next().unwrap_or("").split('?').next().unwrap_or("");
    h.split_once('@').map(|(_, r)| r).unwrap_or(h).to_lowercase()
}

/// A link a platform wrapped to count who opens it: the address inside.
fn unwrap(url: &str) -> Option<String> {
    let start = starts_http(url)?;
    let rest = &url[start..];
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    let host = host.to_lowercase();
    let host_ok = |h: &str| {
        let wrapper = ["l.", "lm."].iter().any(|p| ["instagram.com", "facebook.com", "messenger.com"].iter().any(|d| h == format!("{p}{d}")));
        let google = h.strip_prefix("www.").unwrap_or(h).strip_prefix("google.").is_some_and(|tld| !tld.is_empty() && tld.bytes().all(|b| b.is_ascii_lowercase() || b == b'.'));
        (wrapper, google)
    };
    let (wrapper, google) = host_ok(&host);
    let query = if wrapper {
        path.strip_prefix("l.php?").or_else(|| path.strip_prefix('?'))?
    } else if google {
        path.strip_prefix("url?")?
    } else {
        return None;
    };
    let inside = query.split('&').find(|p| p.starts_with("u=") || p.starts_with("q=") || p.starts_with("url="))?;
    let v = form_decode(inside.split_once('=')?.1);
    starts_http(&v).map(|_| v)
}

/// Takes out of a link what only serves to follow who shared or opened it. The page stays the same.
pub fn clean_link(url: &str) -> String {
    if let Some(inside) = unwrap(url) {
        return clean_link(&inside);
    }
    // Punctuation that ends a sentence is not part of the link.
    let tail_len = url.chars().rev().take_while(|c| ".,;:!?)]}".contains(*c)).count();
    let cut = url.len() - tail_len; // those characters are one byte each
    let (bare, tail) = url.split_at(cut);
    let hash = bare.find('#').unwrap_or(bare.len());
    let fragment = &bare[hash..];
    let Some(q) = bare.find('?').filter(|q| *q < hash) else { return url.to_string() };
    let host = host_of(bare);
    let site: Vec<&str> = ON_SITE
        .iter()
        .filter(|(k, _)| if k.ends_with('.') { host.starts_with(k) || host.contains(&format!(".{k}")) } else { host == *k || host.ends_with(&format!(".{k}")) })
        .flat_map(|(_, v)| v.iter().copied())
        .collect();
    let kept: Vec<&str> = bare[q + 1..hash]
        .split('&')
        .filter(|p| {
            let name = p.split('=').next().unwrap_or("").to_lowercase();
            !p.is_empty()
                && !["utm_", "pk_", "mtm_", "hsa_"].iter().any(|x| name.starts_with(x))
                && !ANYWHERE.contains(&name.as_str())
                && !site.iter().any(|s| s.eq_ignore_ascii_case(&name))
        })
        .collect();
    let mut out = bare[..q].to_string();
    if !kept.is_empty() {
        out.push('?');
        out.push_str(&kept.join("&"));
    }
    out + fragment + tail
}

/// A text with its links cleaned, and how many links changed.
pub fn clean_text(text: &str) -> (String, u32) {
    let lower = text.to_ascii_lowercase();
    if !lower.contains("http") {
        return (text.to_string(), 0);
    }
    let mut out = String::with_capacity(text.len());
    let mut n = 0;
    let mut i = 0;
    while i < text.len() {
        let at = lower[i..].find("http").map(|j| i + j);
        let Some(at) = at else { break };
        let rest = &text[at..];
        match starts_http(rest) {
            Some(scheme) => {
                let end = rest.char_indices().find(|(_, c)| c.is_whitespace() || "<>\"'".contains(*c)).map(|(j, _)| j).unwrap_or(rest.len());
                if end <= scheme {
                    out.push_str(&text[i..at + 4]);
                    i = at + 4;
                    continue;
                }
                out.push_str(&text[i..at]);
                let link = &rest[..end];
                let clean = clean_link(link);
                if clean != link {
                    n += 1;
                }
                out.push_str(&clean);
                i = at + end;
            }
            None => {
                out.push_str(&text[i..at + 4]);
                i = at + 4;
            }
        }
    }
    out.push_str(&text[i..]);
    (out, n)
}

/// Whether a request of a sign-in page only serves to follow the visitor.
pub fn is_tracker(url: &str) -> bool {
    let after = url.split_once("://").map(|(_, r)| r).unwrap_or(url);
    let host = after.split('/').next().unwrap_or("").split(':').next().unwrap_or("").to_lowercase();
    if TRACKERS.iter().any(|t| host == *t || host.ends_with(&format!(".{t}"))) {
        return true;
    }
    let u = url.to_lowercase();
    if u.contains("facebook.com/tr/") || u.contains("facebook.com/tr?") {
        return true;
    }
    if let Some(i) = u.find("connect.facebook.net/")
        && u[i..].contains("fbevents")
    {
        return true;
    }
    if ["instagram.com/ajax/bz", "instagram.com/logging_client_events", "facebook.com/ajax/bz", "facebook.com/a/bz"].iter().any(|p| u.contains(p)) {
        return true;
    }
    let mut from = 0;
    while let Some(j) = u[from..].find("discord.com/api/v") {
        let rest = &u[from + j + "discord.com/api/v".len()..];
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        if digits > 0 && (rest[digits..].starts_with("/science") || rest[digits..].starts_with("/metrics")) {
            return true;
        }
        from += j + 1;
    }
    false
}

/// A link's picture on someone else's server: loading it tells that server the message was seen.
pub fn hides_preview(image: &str) -> bool {
    if !image.starts_with("http") {
        return false;
    }
    let host = image.split_once("://").map(|(_, r)| r).unwrap_or("").split('/').next().unwrap_or("").to_lowercase();
    !NETWORKS_OWN.iter().any(|n| host == *n || host.ends_with(&format!(".{n}")))
}

// ---- Photos ----

/// A JPEG without its EXIF, XMP, IPTC and comments (JFIF, the colour profile and Adobe's
/// colour transform are kept). The app puts the rotation back (it shows).
pub fn clean_jpeg(b: &[u8]) -> Option<Vec<u8>> {
    if b.len() < 4 || b[0] != 0xFF || b[1] != 0xD8 {
        return None;
    }
    let mut out = Vec::with_capacity(b.len());
    out.extend_from_slice(&b[..2]);
    let mut i = 2;
    while i + 4 <= b.len() {
        if b[i] != 0xFF {
            return None;
        }
        let marker = b[i + 1];
        if marker == 0xDA {
            out.extend_from_slice(&b[i..]);
            break;
        }
        let len = ((b[i + 2] as usize) << 8) | b[i + 3] as usize;
        let end = i + 2 + len;
        if len < 2 || end > b.len() {
            return None;
        }
        let keep = match marker {
            0xE0 | 0xEE => true,
            0xE2 => len > 14 && &b[i + 4..i + 15] == b"ICC_PROFILE",
            0xE1..=0xEF | 0xFE => false,
            _ => true,
        };
        if keep {
            out.extend_from_slice(&b[i..end]);
        }
        i = end;
    }
    Some(out)
}

/// How the camera was held (EXIF's Orientation, 1 to 8): 1 when the photo doesn't say.
fn jpeg_orientation(b: &[u8]) -> u8 {
    let mut i = 2;
    while i + 4 <= b.len() && b[i] == 0xFF && b[i + 1] != 0xDA {
        let end = i + 2 + (((b[i + 2] as usize) << 8) | b[i + 3] as usize);
        if b[i + 1] == 0xE1
            && let Some(tiff) = b.get(i + 4..end).and_then(|s| s.strip_prefix(b"Exif\0\0"))
        {
            return tiff_orientation(tiff).unwrap_or(1);
        }
        i = end.max(i + 2);
    }
    1
}

fn tiff_orientation(t: &[u8]) -> Option<u8> {
    let little = t.starts_with(b"II");
    let u16_at = |i: usize| t.get(i..i + 2).map(|x| if little { u16::from_le_bytes([x[0], x[1]]) } else { u16::from_be_bytes([x[0], x[1]]) });
    let hi_lo = (u16_at(4)? as usize, u16_at(6)? as usize);
    let ifd = if little { hi_lo.0 | hi_lo.1 << 16 } else { hi_lo.0 << 16 | hi_lo.1 };
    let entries = u16_at(ifd)? as usize;
    (0..entries).map(|n| ifd + 2 + n * 12).find(|e| u16_at(*e) == Some(0x0112)).and_then(|e| u16_at(e + 8)).filter(|o| (1..=8).contains(o)).map(|o| o as u8)
}

/// A cleaned JPEG with an EXIF block holding its rotation and nothing else, so it isn't shown
/// lying on its side.
fn with_orientation(mut jpg: Vec<u8>, orientation: u8) -> Vec<u8> {
    if orientation > 1 {
        let mut app1 = vec![0xFF, 0xE1, 0, 34];
        app1.extend_from_slice(b"Exif\0\0MM\0\x2A\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0");
        app1.extend_from_slice(&[orientation, 0, 0, 0, 0, 0, 0]);
        jpg.splice(2..2, app1);
    }
    jpg
}

/// A PNG without its text, EXIF and date blocks.
pub fn clean_png(b: &[u8]) -> Option<Vec<u8>> {
    if b.len() < 16 || &b[1..4] != b"PNG" {
        return None;
    }
    let mut out = Vec::with_capacity(b.len());
    out.extend_from_slice(&b[..8]);
    let mut i = 8;
    while i + 12 <= b.len() {
        let len = u32::from_be_bytes(b[i..i + 4].try_into().ok()?) as usize;
        if len > i32::MAX as usize || i + 12 + len > b.len() {
            return None;
        }
        let kind = &b[i + 4..i + 8];
        if ![&b"tEXt"[..], b"zTXt", b"iTXt", b"eXIf", b"tIME"].contains(&kind) {
            out.extend_from_slice(&b[i..i + 12 + len]);
        }
        i += 12 + len;
        if kind == b"IEND" {
            break;
        }
    }
    Some(out)
}

/// A WebP without its EXIF and XMP blocks.
pub fn clean_webp(b: &[u8]) -> Option<Vec<u8>> {
    if b.len() < 16 || &b[..4] != b"RIFF" || &b[8..12] != b"WEBP" {
        return None;
    }
    let mut body = Vec::with_capacity(b.len());
    let mut i = 12;
    while i + 8 <= b.len() {
        let kind = &b[i..i + 4];
        let len = u32::from_le_bytes(b[i + 4..i + 8].try_into().ok()?) as usize;
        if len > i32::MAX as usize {
            return None;
        }
        let end = b.len().min(i + 8 + len + (len & 1));
        if kind != b"EXIF" && kind != b"XMP " {
            let mut chunk = b[i..end].to_vec();
            // The header no longer announces them.
            if kind == b"VP8X" && chunk.len() > 8 {
                chunk[8] &= 0xF3;
            }
            body.extend_from_slice(&chunk);
        }
        i = end;
    }
    let mut out = Vec::with_capacity(body.len() + 12);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&((body.len() + 4) as u32).to_le_bytes());
    out.extend_from_slice(b"WEBP");
    out.extend_from_slice(&body);
    Some(out)
}

/// A photo copied to `to` without what tells where, when and with what it was taken; false
/// when it isn't a JPEG, PNG or WebP this can read.
pub fn clean_file(from: &str, to: &str) -> bool {
    let Ok(b) = std::fs::read(from) else { return false };
    let ext = std::path::Path::new(from).extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    // The extension says it is a picture, its bytes say which: a WebP saved as .jpg is common,
    // and a file that isn't cleaned isn't sent.
    let out = match ext.as_str() {
        "jpg" | "jpeg" | "png" | "webp" => clean_jpeg(&b).map(|o| with_orientation(o, jpeg_orientation(&b))).or_else(|| clean_png(&b)).or_else(|| clean_webp(&b)),
        _ => None,
    };
    match out {
        Some(o) if !o.is_empty() => std::fs::write(to, o).is_ok(),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_lose_their_trackers() {
        assert_eq!(clean_text("vu https://www.instagram.com/reel/ABC/?igsh=xyz&utm_source=ig_web !").0, "vu https://www.instagram.com/reel/ABC/ !");
        assert_eq!(clean_text("https://youtu.be/xyz?si=abc&t=12"), ("https://youtu.be/xyz?t=12".to_string(), 1));
        assert_eq!(clean_link("https://l.instagram.com/?u=https%3A%2F%2Fexample.com%2Fa%3Futm_medium%3Dx%26id%3D3&e=AT0"), "https://example.com/a?id=3");
        assert_eq!(clean_link("https://www.google.com/url?q=https://example.org/x?fbclid=1&sa=D"), "https://example.org/x");
        assert_eq!(clean_text("https://example.com/p?id=4"), ("https://example.com/p?id=4".to_string(), 0));
        assert_eq!(clean_link("https://www.amazon.fr/dp/B0?tag=x&th=1#top."), "https://www.amazon.fr/dp/B0?th=1#top.");
        assert_eq!(clean_link("https://example.com/a?utm_source=x)."), "https://example.com/a).");
        assert_eq!(clean_text("sans lien, http seulement").0, "sans lien, http seulement");
        assert_eq!(clean_text("Ünïcode https://x.com/a?s=20 et https://ex.com/?fbclid=2 fin").0, "Ünïcode https://x.com/a et https://ex.com/ fin");
    }

    #[test]
    fn a_picture_with_another_ones_extension_is_cleaned() {
        let dir = std::env::temp_dir().join(format!("omnicore-shield-{}", crate::engine::session_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        for (kind, data) in [(b"IHDR", &[0u8; 13][..]), (b"tEXt", b"where it was taken"), (b"IEND", b"")] {
            png.extend_from_slice(&(data.len() as u32).to_be_bytes());
            png.extend_from_slice(kind);
            png.extend_from_slice(data);
            png.extend_from_slice(&[0; 4]);
        }
        let (from, to) = (dir.join("a.jpg"), dir.join("b.jpg"));
        std::fs::write(&from, &png).unwrap();
        assert!(clean_file(from.to_str().unwrap(), to.to_str().unwrap()));
        let out = std::fs::read(&to).unwrap();
        assert!(!out.windows(4).any(|w| w == b"tEXt") && out.windows(4).any(|w| w == b"IHDR"));
        std::fs::write(&from, b"not a picture at all").unwrap();
        assert!(!clean_file(from.to_str().unwrap(), to.to_str().unwrap()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_turned_photo_keeps_its_rotation_only() {
        // Little-endian EXIF: Make (0x010F), then Orientation 6.
        let mut tiff = b"II\x2A\0\x08\0\0\0\x02\0".to_vec();
        tiff.extend_from_slice(b"\x0F\x01\x02\0\x04\0\0\0CAM\0");
        tiff.extend_from_slice(b"\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0");
        let mut jpg = vec![0xFF, 0xD8, 0xFF, 0xE1, 0, (8 + tiff.len()) as u8];
        jpg.extend_from_slice(b"Exif\0\0");
        jpg.extend_from_slice(&tiff);
        let rest = [0xFF, 0xDA, 0, 2, 1, 2, 0xFF, 0xD9];
        jpg.extend_from_slice(&rest);
        assert_eq!(jpeg_orientation(&jpg), 6);
        let out = with_orientation(clean_jpeg(&jpg).unwrap(), 6);
        assert_eq!(jpeg_orientation(&out), 6);
        assert!(!out.windows(3).any(|w| w == b"CAM"));
        assert!(out.ends_with(&rest));
        assert_eq!(out.len(), 2 + 36 + rest.len());
        // A photo that isn't turned gets nothing back; a cut EXIF block says nothing.
        assert_eq!(with_orientation(vec![0xFF, 0xD8], 1), [0xFF, 0xD8]);
        assert_eq!(jpeg_orientation(&jpg[..20]), 1);
    }

    #[test]
    fn trackers_and_previews() {
        assert!(is_tracker("https://connect.facebook.net/en_US/fbevents.js"));
        assert!(is_tracker("https://www.google-analytics.com/g/collect?v=2"));
        assert!(is_tracker("https://discord.com/api/v9/science"));
        assert!(!is_tracker("https://discord.com/api/v9/users/@me"));
        assert!(!is_tracker("https://www.instagram.com/api/graphql"));
        assert!(hides_preview("https://tracker.example/pixel.jpg"));
        assert!(!hides_preview("https://scontent-zrh1-1.cdninstagram.com/v/a.jpg"));
        assert!(!hides_preview("content://x"));
    }

    #[test]
    fn photos_lose_their_metadata() {
        // SOI, APP1 (Exif, with a place), APP0, SOS + data, EOI.
        let mut jpg = vec![0xFF, 0xD8, 0xFF, 0xE1, 0x00, 0x08];
        jpg.extend_from_slice(b"Exif\0\0");
        jpg.extend_from_slice(&[0xFF, 0xE0, 0x00, 0x04, 0x4A, 0x46, 0xFF, 0xDA, 0x00, 0x02, 1, 2, 3, 0xFF, 0xD9]);
        let clean = clean_jpeg(&jpg).unwrap();
        assert!(!clean.windows(4).any(|w| w == b"Exif"));
        assert!(clean.ends_with(&[0xFF, 0xDA, 0x00, 0x02, 1, 2, 3, 0xFF, 0xD9]));
        assert!(clean_jpeg(b"not a jpeg").is_none());
        // PNG: signature, a text chunk, IEND.
        let mut png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        png.extend_from_slice(&[0, 0, 0, 3]);
        png.extend_from_slice(b"tEXtabc");
        png.extend_from_slice(&[0, 0, 0, 0]);
        png.extend_from_slice(&[0, 0, 0, 0]);
        png.extend_from_slice(b"IEND");
        png.extend_from_slice(&[0xAE, 0x42, 0x60, 0x82]);
        let clean = clean_png(&png).unwrap();
        assert!(!clean.windows(4).any(|w| w == b"tEXt"));
        assert!(clean.windows(4).any(|w| w == b"IEND"));
        // WebP: VP8X announcing EXIF, then EXIF.
        let mut body = b"VP8X".to_vec();
        body.extend_from_slice(&10u32.to_le_bytes());
        body.extend_from_slice(&[0x0C, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        body.extend_from_slice(b"EXIF");
        body.extend_from_slice(&2u32.to_le_bytes());
        body.extend_from_slice(&[1, 2]);
        let mut webp = b"RIFF".to_vec();
        webp.extend_from_slice(&((body.len() + 4) as u32).to_le_bytes());
        webp.extend_from_slice(b"WEBP");
        webp.extend_from_slice(&body);
        let clean = clean_webp(&webp).unwrap();
        assert!(!clean.windows(4).any(|w| w == b"EXIF"));
        assert_eq!(clean[20] & 0x0C, 0);
    }
}
