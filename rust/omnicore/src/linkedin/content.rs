//! What the app shows of a LinkedIn message: its text (InMail subject first), its photos,
//! files, voice notes and videos (fetched later), replies, shared posts and notices.

use serde_json::{Value, json};

use super::types::{Message, RenderContent, VectorImage};
use crate::richtext::{Rich, Span};

/// A photo, file, voice note or video of a message, downloaded when first shown.
#[derive(Debug, Clone, PartialEq)]
pub struct MediaPart {
    pub msgtype: &'static str,
    /// Its place in `renderContent` (a fresh link is found there again when it expired).
    pub index: usize,
    pub url: String,
    pub mime: String,
    pub name: String,
    pub size: i64,
    pub w: i64,
    pub h: i64,
    pub duration: i64,
    pub voice: bool,
}

/// A message read for the app.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Shown {
    /// Text (with the InMail subject, shared links, forwarded text…); a caption with media.
    pub text: String,
    /// A notice rather than a message (system messages, calls, removed content).
    pub notice: bool,
    pub media: Vec<MediaPart>,
    /// The message this one answers (its URN).
    pub reply_to: Option<String>,
    /// The text is all the engine's words (a heading, a call): their template, parts and the
    /// person's own words after them, for the apps to write in their language (crate::said).
    pub said: Option<(&'static str, Vec<String>, String)>,
    /// The formatting of the text (places in `text`).
    pub spans: Vec<Span>,
    /// The people the text names: (name, profile ID).
    pub mentions: Vec<(String, String)>,
    /// The feed post shared in it (its update URN), whose preview is read later.
    pub shared: Option<String>,
}

/// The kind name LinkedIn's `mediaType` maps to.
fn file_msgtype(mime: &str) -> &'static str {
    if mime.starts_with("image/") {
        "m.image"
    } else if mime.starts_with("video/") {
        "m.video"
    } else if mime.starts_with("audio/") {
        "m.audio"
    } else {
        "m.file"
    }
}

fn add_line(text: &mut String, line: &str) {
    let line = line.trim();
    if line.is_empty() || text.contains(line) {
        return;
    }
    if !text.is_empty() {
        text.push_str("\n\n");
    }
    text.push_str(line);
}

/// The meeting link of a video meeting invite (`/thread/<thread>/conference/<meeting>`).
fn meeting_link(conv: &str, meeting: &Value) -> Option<String> {
    let urn = meeting.pointer("/videoMeeting/entityUrn").or_else(|| meeting.get("entityUrn")).and_then(Value::as_str)?;
    let meeting_id = urn.rsplit(':').next()?;
    let thread = conv.rsplit(',').next()?.trim_end_matches(')');
    (!thread.is_empty() && !meeting_id.is_empty()).then(|| format!("https://www.linkedin.com/thread/{thread}/conference/{meeting_id}"))
}

/// Reads a message for the app; None when there is nothing to show (an empty tombstone).
pub fn shown(m: &Message) -> Option<Shown> {
    let mut s = Shown::default();
    if let Some(subject) = m.subject.as_deref().map(str::trim).filter(|x| !x.is_empty()) {
        s.text = subject.to_string();
    }
    // The body always shows, even when its words are also in the subject (only the very same
    // text isn't said twice).
    let (rich, mentions) = m.body.as_ref().map(super::rich::read).unwrap_or_default();
    let body = rich.text.trim();
    let lead = rich.text.len() - rich.text.trim_start().len();
    if !body.is_empty() && body != s.text {
        if !s.text.is_empty() {
            s.text.push_str("\n\n");
        }
        let at = s.text.len();
        s.text.push_str(body);
        s.spans = rich
            .spans
            .iter()
            .map(|p| Span { start: at + p.start.clamp(lead, lead + body.len()) - lead, end: at + p.end.clamp(lead, lead + body.len()) - lead, style: p.style.clone() })
            .filter(|p| p.end > p.start)
            .collect();
        s.mentions = mentions;
    }
    if m.format() == "SYSTEM" {
        s.notice = true;
    }
    let conv = m.conv_urn();
    let mut understood = false;
    for (index, rc) in m.render_content.iter().enumerate() {
        understood |= part(&mut s, rc, index, &conv);
    }
    if s.text.is_empty() && s.media.is_empty() {
        let fallback = m.render_content_fallback_text.as_deref().unwrap_or("").trim();
        if !fallback.is_empty() {
            s.text = fallback.to_string();
            s.notice = true;
        } else if !m.render_content.is_empty() && !understood {
            s.text = "Message not supported here yet: open LinkedIn to see it.".into();
            s.notice = true;
        } else {
            return None;
        }
    }
    Some(s)
}

/// Adds one rich part; false when its kind isn't known here.
fn part(s: &mut Shown, rc: &RenderContent, index: usize, conv: &str) -> bool {
    if let Some(img) = &rc.vector_image {
        if let Some((url, w, h)) = img.best() {
            s.media.push(MediaPart { msgtype: "m.image", index, url, mime: "image/jpeg".into(), name: String::new(), size: 0, w, h, duration: 0, voice: false });
        }
        return true;
    }
    if let Some(f) = &rc.file {
        let mime = if f.media_type.is_empty() { crate::engine_send::mime_of(&f.name) } else { f.media_type.clone() };
        s.media.push(MediaPart { msgtype: file_msgtype(&mime), index, url: f.url.clone(), mime, name: f.name.clone(), size: f.byte_size, w: 0, h: 0, duration: 0, voice: false });
        return true;
    }
    if let Some(a) = &rc.audio {
        s.media.push(MediaPart { msgtype: "m.audio", index, url: a.url.clone(), mime: "audio/mp4".into(), name: String::new(), size: 0, w: 0, h: 0, duration: a.duration, voice: true });
        return true;
    }
    if let Some(v) = &rc.video {
        if let Some((url, st)) = v.stream() {
            let mime = st.media_type.clone().filter(|m| !m.is_empty()).unwrap_or_else(|| "video/mp4".into());
            s.media.push(MediaPart { msgtype: "m.video", index, url: url.to_string(), mime, name: String::new(), size: st.size, w: st.width, h: st.height, duration: v.duration, voice: false });
        }
        return true;
    }
    if let Some(x) = &rc.external_media {
        if let Some(media) = [&x.media, &x.preview_media].into_iter().flatten().find(|m| !m.url.is_empty()) {
            s.media.push(MediaPart {
                msgtype: "m.image", index, url: media.url.clone(), mime: "image/gif".into(), name: String::new(), size: 0,
                w: media.original_width, h: media.original_height, duration: 0, voice: false,
            });
        }
        return true;
    }
    if let Some(r) = &rc.replied_message_content {
        s.reply_to = r.original_message.as_ref().map(|o| o.entity_urn.clone()).filter(|u| !u.is_empty());
        return true;
    }
    if let Some(f) = &rc.forwarded_message_content {
        let from = f.original_sender.as_ref().map(|p| p.name()).unwrap_or_default();
        let body = f.forwarded_body.as_ref().map(|b| b.text.clone()).unwrap_or_default();
        let head = if from.is_empty() { "Forwarded".to_string() } else { format!("Forwarded from {from}") };
        if s.text.is_empty() {
            let template = if from.is_empty() { "Forwarded:" } else { "Forwarded from %1$s:" };
            s.said = Some((template, if from.is_empty() { vec![] } else { vec![from.clone()] }, format!("\n{}", body.trim())));
        }
        add_line(&mut s.text, &format!("{head}:\n{body}"));
        return true;
    }
    if let Some(h) = &rc.host_urn_data {
        if let Some(link) = super::urn::feed_link(&h.host_urn) {
            add_line(&mut s.text, &link);
            if h.kind == "FEED_UPDATE" {
                s.shared = Some(h.host_urn.clone());
            }
        }
        return true;
    }
    if let Some(a) = &rc.away_message {
        add_line(&mut s.text, a.text.as_ref().map(|t| t.text.as_str()).unwrap_or(""));
        return true;
    }
    if let Some(c) = &rc.call_message_content {
        add_line(&mut s.text, if c.call_status == "MISSED" { "Missed call" } else { "Voice call" });
        s.notice = true;
        return true;
    }
    if let Some(v) = &rc.video_meeting {
        match meeting_link(conv, v) {
            Some(link) => {
                if s.text.is_empty() {
                    s.said = Some(("Video meeting: %1$s", vec![link.clone()], String::new()));
                }
                add_line(&mut s.text, &format!("Video meeting: {link}"))
            }
            None => add_line(&mut s.text, "Video meeting"),
        }
        return true;
    }
    if let Some(u) = &rc.unavailable_content {
        let reason = u.unavailable_reason.as_ref().map(|t| t.text.trim().to_string()).filter(|t| !t.is_empty()).unwrap_or_else(|| "This content isn't available.".into());
        add_line(&mut s.text, &reason);
        s.notice = true;
        return true;
    }
    false
}

/// A text message's content (a notice for system messages and calls).
pub fn text_content(s: &Shown) -> Value {
    let mut c = json!({ "msgtype": if s.notice { "m.notice" } else { "m.text" }, "body": s.text });
    if let Some((template, args, rest)) = &s.said {
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        // Only when nothing else was added to the text.
        if crate::said::fill(template, &args) + rest == s.text {
            crate::said::mark_then(&mut c, template, &args, rest);
        }
    }
    if !s.spans.is_empty() {
        Rich { text: s.text.clone(), spans: s.spans.clone() }.content_fields(&mut c);
    }
    if !s.mentions.is_empty() {
        c["com.omnichat.mentions"] =
            s.mentions.iter().map(|(name, id)| (name.clone(), json!(crate::inbox::Inbox::user_id(super::NET, id)))).collect::<serde_json::Map<_, _>>().into();
    }
    c
}

/// The preview of a shared feed post, from LinkedIn's answer about it (normalized: every
/// object in `included`): who posted, what they wrote, its picture. None when it says nothing.
pub fn feed_preview(answer: &Value, update: &str, link: &str) -> Option<Value> {
    let included = answer["included"].as_array()?;
    let post = included.iter().find(|i| i["entityUrn"] == update && !i["commentary"].is_null()).or_else(|| included.iter().find(|i| i["entityUrn"] == update))?;
    let picture = |v: &Value| serde_json::from_value::<VectorImage>(v.clone()).ok().and_then(|i| i.best_url());
    let mut p = json!({ "matched_url": link, "og:url": link });
    let mut set = |key: &str, v: Option<String>| {
        if let Some(v) = v.map(|v| v.trim().to_string()).filter(|v| !v.is_empty()) {
            p[key] = json!(v);
        }
    };
    set("og:title", post.pointer("/actor/name/text").and_then(Value::as_str).map(str::to_string));
    // Its text as it is, or inside a text object.
    let words = &post["commentary"]["text"];
    set("og:description", words.as_str().or_else(|| words["text"].as_str()).map(str::to_string));
    let image = included.iter().find(|i| !i["thumbnail"].is_null()).and_then(|i| picture(&i["thumbnail"])).or_else(|| {
        ["/content/articleComponent/largeImage", "/content/imageComponent/images/0"]
            .iter()
            .find_map(|at| post.pointer(at)?.pointer("/attributes/0/detailData/vectorImage").and_then(picture))
    });
    set("og:image", image.filter(|u| u.starts_with("https://")));
    p.as_object().is_some_and(|o| o.len() > 2).then_some(p)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn msg(v: Value) -> Message {
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn the_specs_message_reads_with_its_reactions() {
        let m = msg(json!({
            "entityUrn": "urn:li:msg_message:(urn:li:fsd_profile:ME,2-XyZ==)", "deliveredAt": 1764950000000i64,
            "sender": { "entityUrn": "urn:li:msg_messagingParticipant:urn:li:fsd_profile:ACoAAada" },
            "body": { "text": "Hello @Ada Lovelace", "attributes": [
                { "start": 6, "length": 13, "attributeKind": { "entity": { "urn": "urn:li:fsd_profile:ACoAAada" }, "bold": null } },
                { "start": 99, "length": 3, "attributeKind": { "entity": { "urn": "x" } } } ] },
            "subject": "Opportunity", "messageBodyRenderFormat": "DEFAULT",
            "conversationUrn": "urn:li:msg_conversation:(urn:li:fsd_profile:ME,2-AbCd==)",
            "renderContent": [], "renderContentFallbackText": null,
            "reactionSummaries": [ { "emoji": "👍", "count": 2, "firstReactedAt": 1764950001000i64, "viewerReacted": true } ],
            "unknownField": { "x": 1 }
        }));
        let s = shown(&m).unwrap();
        assert_eq!(s.text, "Opportunity\n\nHello @Ada Lovelace");
        assert!(!s.notice);
        assert_eq!(m.body.as_ref().unwrap().mentions(), vec![(6, 13, "urn:li:fsd_profile:ACoAAada".to_string())], "the span out of the text is dropped");
        assert_eq!(m.reaction_summaries.as_ref().unwrap()[0].count, 2);
        assert!(m.reaction_summaries.as_ref().unwrap()[0].viewer_reacted);
    }

    #[test]
    fn attachments_become_media_with_the_text_as_caption() {
        let m = msg(json!({
            "entityUrn": "urn:li:msg_message:(a,b)", "body": { "text": "see" },
            "renderContent": [
                { "vectorImage": { "rootUrl": "https://media.licdn.com/dms/image/v2/ABC/", "artifacts": [
                    { "width": 100, "height": 100, "fileIdentifyingUrlPathSegment": "100_100/0/1?e=1&t=S", "expiresAt": 1 },
                    { "width": 800, "height": 600, "fileIdentifyingUrlPathSegment": "800_800/0/1?e=1&t=S", "expiresAt": 1 } ] } },
                { "file": { "assetUrn": "urn:li:digitalmediaAsset:1", "byteSize": 1234, "mediaType": "application/pdf", "name": "cv.pdf", "url": "https://www.linkedin.com/dms/f" } },
                { "audio": { "url": "https://www.linkedin.com/dms/a", "duration": 12000 } },
                { "video": { "progressiveStreams": [ { "streamingLocations": [ { "url": "https://dms.licdn.com/v" } ], "size": 9, "width": 640, "height": 360, "mediaType": "video/mp4" } ], "duration": 3000 } },
                { "externalMedia": { "media": { "url": "https://media.licdn.com/gif", "originalWidth": 200, "originalHeight": 100 }, "title": "lol" } },
                { "somethingNew": { "x": 1 } }
            ]
        }));
        let s = shown(&m).unwrap();
        assert_eq!(s.text, "see");
        let kinds: Vec<(&str, usize)> = s.media.iter().map(|p| (p.msgtype, p.index)).collect();
        assert_eq!(kinds, vec![("m.image", 0), ("m.file", 1), ("m.audio", 2), ("m.video", 3), ("m.image", 4)]);
        assert_eq!(s.media[0].url, "https://media.licdn.com/dms/image/v2/ABC/800_800/0/1?e=1&t=S");
        assert_eq!((s.media[0].w, s.media[0].h), (800, 600));
        assert_eq!((s.media[1].name.as_str(), s.media[1].size, s.media[1].mime.as_str()), ("cv.pdf", 1234, "application/pdf"));
        assert!(s.media[2].voice && s.media[2].duration == 12000);
        assert_eq!(s.media[4].mime, "image/gif");
    }

    #[test]
    fn replies_shared_posts_calls_and_meetings() {
        let conv = "urn:li:msg_conversation:(urn:li:fsd_profile:ME,2-Thread==)";
        let m = msg(json!({
            "entityUrn": "urn:li:msg_message:(a,b)", "conversationUrn": conv, "body": { "text": "look" },
            "renderContent": [
                { "repliedMessageContent": { "originalMessage": { "entityUrn": "urn:li:msg_message:(a,orig)" } } },
                { "hostUrnData": { "type": "FEED_UPDATE", "hostUrn": "urn:li:fsd_update:(urn:li:activity:71,MESSAGING_RESHARE,EMPTY,DEFAULT,false)" } },
                { "videoMeeting": { "videoMeeting": { "entityUrn": "urn:li:videoMeeting:M42" } } }
            ]
        }));
        let s = shown(&m).unwrap();
        assert_eq!(s.reply_to.as_deref(), Some("urn:li:msg_message:(a,orig)"));
        assert_eq!(s.text, "look\n\nhttps://www.linkedin.com/feed/update/urn:li:activity:71\n\nVideo meeting: https://www.linkedin.com/thread/2-Thread==/conference/M42");
        let call = msg(json!({ "entityUrn": "x", "renderContent": [ { "callMessageContent": { "callStatus": "MISSED" } } ] }));
        let s = shown(&call).unwrap();
        assert!(s.notice && s.text == "Missed call");
    }

    /// Formatting after the subject and before what follows the text; mentions as the app
    /// keeps them.
    #[test]
    fn formatted_text_keeps_its_place() {
        let m = msg(json!({
            "entityUrn": "x", "subject": "Job", "body": { "text": " Hi @Ada, now", "attributes": [
                { "start": 4, "length": 4, "attributeKind": { "entity": { "urn": "urn:li:fsd_profile:ACoAAada" } } },
                { "start": 10, "length": 3, "attributeKind": { "bold": {}, "entity": null } } ] },
            "renderContent": [ { "awayMessage": { "text": { "text": "Away <today>" } } } ]
        }));
        let c = text_content(&shown(&m).unwrap());
        assert_eq!(c["body"], "Job\n\nHi @Ada, now\n\nAway <today>");
        assert_eq!(c["formatted_body"], "Job<br><br>Hi @Ada, <b>now</b><br><br>Away &lt;today&gt;");
        assert_eq!(c["com.omnichat.mentions"], json!({ "Ada": crate::inbox::Inbox::user_id("linkedin", "ACoAAada") }));
    }

    #[test]
    fn a_shared_posts_preview() {
        let update = "urn:li:fsd_update:(urn:li:activity:71,MESSAGING_RESHARE,EMPTY,DEFAULT,false)";
        let link = "https://www.linkedin.com/feed/update/urn:li:activity:71";
        let image = |root: &str| json!({ "rootUrl": root, "artifacts": [{ "width": 80, "height": 40, "fileIdentifyingUrlPathSegment": "s" }, { "width": 800, "height": 400, "fileIdentifyingUrlPathSegment": "l" }] });
        let post = |commentary: Value| json!({ "entityUrn": update, "actor": { "name": { "text": "Ada Lovelace" } }, "commentary": commentary,
            "content": { "imageComponent": { "images": [{ "attributes": [{ "detailData": { "vectorImage": image("https://media.licdn.com/p/") } }] }] } } });
        let other = json!({ "entityUrn": "urn:li:x:1", "actor": { "name": { "text": "Someone" } }, "thumbnail": null });
        let p = feed_preview(&json!({ "included": [other, post(json!({ "text": { "text": "Engines\n" } }))] }), update, link).unwrap();
        assert_eq!(p, json!({ "matched_url": link, "og:url": link, "og:title": "Ada Lovelace", "og:description": "Engines", "og:image": "https://media.licdn.com/p/l" }));
        // The text as a plain string; a thumbnail comes first.
        let p = feed_preview(&json!({ "included": [post(json!({ "text": "Words" })), { "thumbnail": image("https://media.licdn.com/t/") }] }), update, link).unwrap();
        assert_eq!((p["og:description"].as_str(), p["og:image"].as_str()), (Some("Words"), Some("https://media.licdn.com/t/l")));
        assert_eq!(feed_preview(&json!({ "included": [other] }), update, link), None);
        assert_eq!(feed_preview(&json!({ "included": [{ "entityUrn": update }] }), update, link), None, "nothing to show");
    }

    #[test]
    fn fallbacks_and_tombstones() {
        let unknown = msg(json!({ "entityUrn": "x", "renderContent": [ { "brandNew": {} } ], "renderContentFallbackText": "Sent an attachment" }));
        assert_eq!(shown(&unknown).unwrap(), Shown { text: "Sent an attachment".into(), notice: true, ..Default::default() });
        let bare = msg(json!({ "entityUrn": "x", "renderContent": [ { "brandNew": {} } ] }));
        assert!(shown(&bare).unwrap().text.contains("not supported"));
        let empty = msg(json!({ "entityUrn": "x", "messageBodyRenderFormat": "RECALLED", "body": { "text": "" } }));
        assert_eq!(shown(&empty), None);
        let system = msg(json!({ "entityUrn": "x", "messageBodyRenderFormat": "SYSTEM", "body": { "text": "Ada added Bob" } }));
        assert_eq!(text_content(&shown(&system).unwrap()), json!({ "msgtype": "m.notice", "body": "Ada added Bob" }));
        let away = msg(json!({ "entityUrn": "x", "body": { "text": "" }, "renderContent": [ { "awayMessage": { "text": { "text": "I'm away" } } } ] }));
        assert_eq!(shown(&away).unwrap().text, "I'm away");
        let fwd = msg(json!({ "entityUrn": "x", "renderContent": [ { "forwardedMessageContent": { "forwardedBody": { "text": "hi" },
            "originalSender": { "entityUrn": "urn:li:msg_messagingParticipant:urn:li:fsd_profile:B", "participantType": { "organization": { "name": { "text": "ACME" } } } } } } ] }));
        assert_eq!(shown(&fwd).unwrap().text, "Forwarded from ACME:\nhi");
    }

    #[test]
    fn nulls_anywhere_are_tolerated() {
        let m = msg(json!({ "entityUrn": "x", "deliveredAt": null, "body": null, "renderContent": null, "reactionSummaries": null, "sender": null }));
        assert_eq!(m.delivered_at, 0);
        assert_eq!(shown(&m), None);
    }

    /// A body whose words are in the subject still shows; the first empty link doesn't hide the
    /// next one.
    #[test]
    fn nothing_usable_is_hidden() {
        let read = |v: serde_json::Value| shown(&serde_json::from_value::<Message>(v).unwrap()).unwrap();
        assert_eq!(read(serde_json::json!({ "subject": "Job offer for you", "body": { "text": "offer" } })).text, "Job offer for you\n\noffer");
        assert_eq!(read(serde_json::json!({ "subject": "Hello", "body": { "text": "Hello" } })).text, "Hello");
        let gif = read(serde_json::json!({ "renderContent": [{ "externalMedia": { "media": { "url": "" }, "previewMedia": { "url": "https://x/y.gif" } } }] }));
        assert_eq!(gif.media[0].url, "https://x/y.gif");
        let video = read(serde_json::json!({ "renderContent": [{ "video": { "progressiveStreams": [
            { "streamingLocations": [{ "url": "" }] }, { "width": 9, "streamingLocations": [{ "url": "" }, { "url": "https://x/v.mp4" }] }] } }] }));
        assert_eq!((video.media[0].url.as_str(), video.media[0].w), ("https://x/v.mp4", 9));
    }
}
