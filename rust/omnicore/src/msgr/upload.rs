//! Files for non-encrypted chats, as messenger.com uploads them: one multipart POST to
//! `/ajax/mercury/upload.php` (the page's form tokens in the query, the file in a part named
//! `farr`); the answer names the file's new ID (`image_id`, `video_id`, `audio_id`, `gif_id` or
//! `file_id`), which a send task then carries in `attachment_fbids`. The same ID sets a group's
//! picture (task 37).

use serde_json::Value as Json;

use super::session::Session;

pub const UPLOAD_URL: &str = "https://www.messenger.com/ajax/mercury/upload.php";

/// A file to upload.
pub struct Upload<'a> {
    pub data: &'a [u8],
    pub file_name: &'a str,
    pub mime: &'a str,
    /// A voice message (rather than an audio file).
    pub voice: bool,
}

/// The query string of the upload: the form tokens of the page read.
pub fn query(s: &Session, req: u32) -> Vec<(&'static str, String)> {
    let mut q = vec![
        ("__user", s.fbid.to_string()),
        ("__a", "1".to_string()),
        ("__req", format!("{req:x}")),
        ("__comet_req", "15".to_string()),
        ("fb_dtsg", s.fb_dtsg.clone()),
        ("jazoest", s.jazoest.clone()),
        ("lsd", s.lsd.clone()),
    ];
    if let Some(r) = s.revision {
        q.push(("__rev", r.to_string()));
        q.push(("__spin_r", r.to_string()));
    }
    q
}

/// The multipart body; gives (body, content type).
pub fn body(u: &Upload) -> (Vec<u8>, String) {
    let mut r = [0u8; 8];
    let _ = getrandom::getrandom(&mut r);
    let boundary = format!("----WebKitFormBoundary{}", r.iter().map(|b| format!("{b:02x}")).collect::<String>());
    let mut out = Vec::with_capacity(u.data.len() + 512);
    if u.voice {
        out.extend(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"voice_clip\"\r\n\r\ntrue\r\n").as_bytes());
    }
    // Quotes and line breaks can't be in the header's file name.
    let name: String = u.file_name.chars().map(|c| if matches!(c, '"' | '\r' | '\n' | '\\') { '_' } else { c }).collect();
    let name = if name.is_empty() { "file".to_string() } else { name };
    out.extend(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"farr\"; filename=\"{name}\"\r\nContent-Type: {}\r\n\r\n", u.mime).as_bytes());
    out.extend_from_slice(u.data);
    out.extend(format!("\r\n--{boundary}--\r\n").as_bytes());
    (out, format!("multipart/form-data; boundary={boundary}"))
}

/// The file's ID out of the answer (`for (;;);` then JSON; `payload.metadata` is a list for
/// pictures, an object keyed "0" for videos and sounds).
pub fn parse_answer(text: &str) -> Result<i64, String> {
    let json = text.trim_start().strip_prefix("for (;;);").unwrap_or(text);
    let v: Json = serde_json::from_str(json.trim()).map_err(|_| "Messenger's upload answer is not JSON".to_string())?;
    if v["error"].as_i64().unwrap_or(0) != 0 {
        let why = v["errorDescription"].as_str().or_else(|| v["errorSummary"].as_str()).unwrap_or("refused");
        return Err(format!("Messenger refused the file: {why}"));
    }
    if v["redirect"].as_str().is_some_and(|r| r.contains("/consent/")) {
        return Err("Messenger asks to accept its terms first: open messenger.com once".into());
    }
    let meta = &v["payload"]["metadata"];
    let entry = match meta {
        Json::Array(a) => a.first().cloned().unwrap_or(Json::Null),
        Json::Object(o) => o.get("0").cloned().or_else(|| o.values().next().cloned()).unwrap_or(Json::Null),
        _ => Json::Null,
    };
    let id_of = |k: &str| match &entry[k] {
        Json::Number(n) => n.as_i64(),
        Json::String(s) => s.parse().ok(),
        _ => None,
    };
    ["video_id", "audio_id", "image_id", "gif_id", "file_id", "fbid"]
        .iter()
        .filter_map(|k| id_of(k))
        .find(|id| *id != 0)
        .ok_or_else(|| "Messenger's upload answer names no file".to_string())
}

/// Uploads a file for the chat `thread_key`; gives its ID.
pub async fn upload(http: &wreq::Client, s: &Session, thread_key: i64, u: &Upload<'_>) -> Result<i64, String> {
    let url = url::Url::parse_with_params(UPLOAD_URL, query(s, 1)).map_err(|e| e.to_string())?;
    let (body, content_type) = body(u);
    let resp = http
        .post(url.as_str())
        .header("Cookie", &s.cookies)
        .header("User-Agent", &s.user_agent)
        .headers(crate::client_id::hints_for(&s.user_agent))
        .header("Accept", "*/*")
        .header("Content-Type", content_type)
        .header("Origin", "https://www.messenger.com")
        .header("Referer", format!("https://www.messenger.com/t/{thread_key}/"))
        .header("Sec-Fetch-Dest", "empty")
        .header("Sec-Fetch-Mode", "cors")
        .header("Sec-Fetch-Site", "same-origin")
        .timeout(std::time::Duration::from_secs(300))
        .body(body)
        .send()
        .await
        .map_err(|e| format!("upload: {e}"))?;
    let status = resp.status();
    let text = resp.text().await.map_err(|e| format!("upload: {e}"))?;
    if !status.is_success() {
        return Err(format!("Messenger's upload answered {status}"));
    }
    parse_answer(&text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers() {
        assert_eq!(parse_answer(r#"for (;;);{"__ar":1,"payload":{"uploadID":"x","metadata":[{"image_id":123,"filename":"a.jpg","filetype":"image/jpeg"}]}}"#), Ok(123));
        assert_eq!(parse_answer(r#"for (;;);{"payload":{"metadata":{"0":{"video_id":"9007199254740993","filename":"v.mp4"}}}}"#), Ok(9007199254740993));
        assert_eq!(parse_answer(r#"{"payload":{"metadata":{"0":{"audio_id":0,"file_id":77}}}}"#), Ok(77));
        assert!(parse_answer(r#"for (;;);{"error":1357004,"errorSummary":"Sorry, something went wrong"}"#).unwrap_err().contains("something went wrong"));
        assert!(parse_answer(r#"for (;;);{"payload":{"metadata":[]}}"#).is_err());
    }

    #[test]
    fn multipart() {
        let (b, ct) = body(&Upload { data: b"DATA", file_name: "a\"b.ogg", mime: "audio/ogg", voice: true });
        let boundary = ct.strip_prefix("multipart/form-data; boundary=").unwrap();
        let text = String::from_utf8(b).unwrap();
        assert!(text.starts_with(&format!("--{boundary}\r\nContent-Disposition: form-data; name=\"voice_clip\"")));
        assert!(text.contains("name=\"farr\"; filename=\"a_b.ogg\"\r\nContent-Type: audio/ogg\r\n\r\nDATA\r\n"));
        assert!(text.ends_with(&format!("--{boundary}--\r\n")));
    }
}
