//! What the app shows of a Slack message: its text (or a bot's card), its files (fetched
//! later), its notices.

use serde_json::{Value, json};

use super::text::{self, Names, Text};
use crate::richtext::{Span, Style};

/// A file of a message, downloaded when first shown.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FilePart {
    pub id: String,
    pub msgtype: &'static str,
    pub url: String,
    pub mime: String,
    pub name: String,
    pub size: i64,
    pub w: i64,
    pub h: i64,
    pub duration: i64,
    pub voice: bool,
}

#[derive(Debug, Default)]
pub struct Shown {
    pub text: Text,
    pub files: Vec<FilePart>,
    /// A line of the chat written by the engine (someone joined, a call).
    pub notice: Option<Value>,
    /// The text is Slack's own, about the channel.
    pub system: bool,
}

/// Lines Slack writes about the channel itself.
const SYSTEM: &[&str] = &[
    "channel_topic", "group_topic", "channel_purpose", "group_purpose", "channel_name", "group_name", "channel_archive", "group_archive", "channel_unarchive",
    "group_unarchive", "pinned_item", "unpinned_item", "bot_add", "bot_remove", "bot_enable", "bot_disable", "channel_convert_to_private", "channel_convert_to_public",
    "channel_posting_permissions", "reminder_add", "app_conversation_join", "app_conversation_leave", "sh_room_shared",
];

fn msgtype(mime: &str) -> &'static str {
    match mime.split('/').next().unwrap_or_default() {
        "image" => "m.image",
        "video" => "m.video",
        "audio" => "m.audio",
        _ => "m.file",
    }
}

fn link(label: &str, url: &str) -> Text {
    let mut t = Text::plain(label);
    if label != url && !label.is_empty() && text::opens(url) {
        t.rich.spans.push(Span { start: 0, end: label.len(), style: Style::Link(url.to_string()) });
    }
    t
}

/// A file as the app shows it: something to download, or (a canvas, a file kept elsewhere) a link.
fn file(f: &Value, s: &mut Shown) {
    let g = |k: &str| f[k].as_str().unwrap_or_default();
    let mode = g("mode");
    if mode == "tombstone" {
        return;
    }
    let title = [g("title"), g("name")].into_iter().find(|t| !t.is_empty()).unwrap_or("file").to_string();
    let url = [g("url_private_download"), g("url_private")].into_iter().find(|u| !u.is_empty()).unwrap_or_default();
    if mode == "hidden_by_limit" {
        s.text.line(Text::plain(&title));
        return;
    }
    if f["is_external"].as_bool() == Some(true) || matches!(g("filetype"), "quip" | "canvas" | "list") {
        let to = [g("permalink"), g("url_private")].into_iter().find(|u| u.starts_with("https://")).unwrap_or_default();
        s.text.line(if to.is_empty() { Text::plain(&title) } else { link(&title, to) });
        return;
    }
    let name = if g("name").is_empty() { title } else { g("name").to_string() };
    let mut mime = g("mimetype").to_string();
    if mime.is_empty() {
        mime = crate::engine_send::mime_of(&name);
    }
    let voice = g("subtype") == "slack_audio";
    let n = |k: &str| f[k].as_i64().unwrap_or(0);
    s.files.push(FilePart {
        id: g("id").into(),
        // Slack's voice clips come as "audio/webm" or "audio/mp4", sometimes named a video.
        msgtype: if voice { "m.audio" } else { msgtype(&mime) },
        url: url.into(),
        mime,
        name,
        size: n("size"),
        w: n("original_w"),
        h: n("original_h"),
        duration: n("duration_ms"),
        voice,
    });
}

/// An attachment: a message shared here, or what a bot shows beside its text. The preview of
/// a link the sender wrote isn't shown again.
fn attachment(a: &Value, names: &Names, bot: bool, out: &mut Text) {
    let g = |k: &str| a[k].as_str().unwrap_or_default();
    let shared = a["is_msg_unfurl"].as_bool() == Some(true) || a["is_share"].as_bool() == Some(true);
    // A table someone wrote comes this way, beside their text.
    let table = a["blocks"].as_array().is_some_and(|l| l.iter().any(|b| b["type"].as_str() == Some("table")));
    if !shared && !table && (!bot || !g("from_url").is_empty() || !g("original_url").is_empty()) && !out.is_empty() {
        return;
    }
    let mut t = Text::default();
    t.line(text::from_mrkdwn(g("pretext"), names));
    let author = [g("author_name"), g("author_subname")].into_iter().find(|n| !n.is_empty()).unwrap_or_default();
    if !author.is_empty() {
        let mut who = Text::plain(author);
        who.rich.spans.push(Span { start: 0, end: author.len(), style: Style::Bold });
        t.line(who);
    }
    let title = text::unescape(g("title"));
    t.line(if g("title_link").is_empty() { Text::plain(&title) } else { link(&title, g("title_link")) });
    let body = a["message_blocks"].as_array().into_iter().flatten().find_map(|b| text::from_blocks(&b["message"]["blocks"], names)).or_else(|| text::from_blocks(&a["blocks"], names));
    t.line(body.unwrap_or_else(|| text::from_mrkdwn(g("text"), names)));
    for f in a["fields"].as_array().into_iter().flatten() {
        let (k, v) = (f["title"].as_str().unwrap_or_default(), f["value"].as_str().unwrap_or_default());
        t.line(text::from_mrkdwn(&if k.is_empty() { v.to_string() } else { format!("{k}: {v}") }, names));
    }
    // Slack's own words for an attachment without a fallback say nothing.
    if t.is_empty() && g("fallback") != "[no preview available]" {
        t.line(text::from_mrkdwn(g("fallback"), names));
    }
    t.line(text::buttons(&a["actions"], names));
    if g("image_url").starts_with("https://") {
        t.line(link(if title.is_empty() { "image" } else { &title }, g("image_url")));
    }
    if shared && !t.is_empty() {
        t.rich.spans.insert(0, Span { start: 0, end: t.rich.text.len(), style: Style::Quote });
    }
    out.line(t);
}

/// Reads a message for the app; None when there is nothing to show.
pub fn shown(m: &Value, names: &Names) -> Option<Shown> {
    let sub = m["subtype"].as_str().unwrap_or_default();
    let mut s = Shown::default();
    let who = || {
        let n = (names.user)(m["user"].as_str().unwrap_or_default());
        if n.is_empty() { m["user_profile"]["display_name"].as_str().unwrap_or("Someone").to_string() } else { n }
    };
    match sub {
        "channel_join" | "group_join" => {
            s.notice = Some(crate::said::notice("%1$s joined the group", &[&who()]));
            return Some(s);
        }
        "channel_leave" | "group_leave" => {
            s.notice = Some(crate::said::notice("%1$s left the group", &[&who()]));
            return Some(s);
        }
        "huddle_thread" | "sh_room_created" => {
            s.notice = Some(json!({ "msgtype": "m.notice", "body": "Started a call", (crate::names::NOTICE): { "kind": "call_started" } }));
            return Some(s);
        }
        "tombstone" | "message_replied" | "assistant_app_thread" => return None,
        _ => {}
    }
    s.system = SYSTEM.contains(&sub);
    // A kind this client doesn't know, that Slack itself doesn't show.
    if m["hidden"].as_bool() == Some(true) && !s.system {
        return None;
    }
    s.text = text::from_blocks(&m["blocks"], names).unwrap_or_else(|| text::from_mrkdwn(m["text"].as_str().unwrap_or_default(), names));
    for f in m["files"].as_array().into_iter().flatten() {
        file(f, &mut s);
    }
    // Pictures of a card kept on Slack: files like any other.
    for b in m["blocks"].as_array().into_iter().flatten().filter(|b| b["type"].as_str() == Some("image") && b["slack_file"].is_object()) {
        let (id, url) = (b["slack_file"]["id"].as_str().unwrap_or_default(), b["slack_file"]["url"].as_str().unwrap_or_default());
        if id.is_empty() && url.is_empty() {
            continue;
        }
        let name = url.rsplit('/').next().filter(|n| n.contains('.')).unwrap_or("image.png").to_string();
        s.files.push(FilePart { id: id.into(), msgtype: "m.image", url: url.into(), mime: crate::engine_send::mime_of(&name), name, ..Default::default() });
    }
    let bot = m["bot_id"].is_string() || sub == "bot_message";
    for a in m["attachments"].as_array().into_iter().flatten() {
        attachment(a, names, bot, &mut s.text);
    }
    (!s.text.is_empty() || !s.files.is_empty()).then_some(s)
}

/// The content fields of a text; what only Slack has (the thread, the workspace's emoji) in
/// a field of its own.
pub fn dress(c: &mut Value, t: &Text, thread: Option<&str>) {
    let mut own = serde_json::Map::new();
    if let Some(ts) = thread {
        own.insert("thread".into(), json!(ts));
    }
    if !t.emojis.is_empty() {
        own.insert("emojis".into(), emoji_list(&t.emojis));
    }
    if !own.is_empty() {
        c[KEY] = Value::Object(own);
    }
}

/// The workspace's own emoji of a text: (":name:", picture).
pub fn emoji_list(l: &[(String, String)]) -> Value {
    json!(l.iter().map(|(t, url)| json!({ "t": t, "url": url })).collect::<Vec<_>>())
}

pub const KEY: &str = "com.omnichat.slack";

pub fn text_content(s: &Shown, thread: Option<&str>) -> Value {
    let mut c = json!({ "msgtype": if s.system { "m.notice" } else { "m.text" } });
    s.text.rich.content_fields(&mut c);
    dress(&mut c, &s.text, thread);
    c
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(m: Value) -> Option<Shown> {
        shown(&m, &Names { user: &|u| if u == "U1" { "Ana".into() } else { String::new() }, channel: &|_| None, group: &|_| None, emoji: &|_| None, open: "" })
    }

    #[test]
    fn messages_are_read() {
        assert_eq!(read(json!({ "text": "hi <@U1>" })).unwrap().text.rich.text, "hi @Ana");
        let s = read(json!({ "subtype": "channel_join", "user": "U1", "text": "<@U1> has joined the channel" })).unwrap();
        assert_eq!(s.notice.unwrap()["body"], "Ana joined the group");
        let s = read(json!({ "subtype": "channel_topic", "text": "<@U1> set the channel topic: x" })).unwrap();
        assert_eq!(text_content(&s, None)["msgtype"], "m.notice");
        assert!(read(json!({ "subtype": "new_kind", "hidden": true, "text": "x" })).is_none());
        assert!(read(json!({ "text": "" })).is_none());
    }

    #[test]
    fn files_are_read() {
        let s = read(json!({ "text": "look", "files": [
            { "id": "F1", "name": "a.png", "mimetype": "image/png", "url_private": "https://files.slack.com/a", "url_private_download": "https://files.slack.com/d/a", "original_w": 4, "original_h": 3, "size": 9 },
            { "id": "F2", "name": "audio.webm", "mimetype": "audio/webm", "subtype": "slack_audio", "duration_ms": 1500, "url_private": "https://files.slack.com/b" },
            { "id": "F3", "mode": "tombstone" },
            { "id": "F4", "filetype": "quip", "title": "Plan", "permalink": "https://acme.slack.com/docs/T1/F4" } ] })).unwrap();
        assert_eq!(s.files.iter().map(|f| (f.id.as_str(), f.msgtype, f.voice)).collect::<Vec<_>>(), [("F1", "m.image", false), ("F2", "m.audio", true)]);
        assert_eq!(s.files[0].url, "https://files.slack.com/d/a");
        assert_eq!(s.text.rich.text, "look\nPlan");
    }

    #[test]
    fn a_cards_picture_kept_on_slack_is_a_file() {
        let s = read(json!({ "bot_id": "B1", "text": "", "blocks": [{ "type": "image", "alt_text": "chart", "slack_file": { "id": "F9" } }] })).unwrap();
        assert_eq!(s.files.iter().map(|f| (f.id.as_str(), f.msgtype, f.mime.as_str())).collect::<Vec<_>>(), [("F9", "m.image", "image/png")]);
    }

    #[test]
    fn attachments_are_read_once() {
        // A link's preview isn't shown beside the link.
        let s = read(json!({ "text": "<https://a.example>", "attachments": [{ "from_url": "https://a.example", "title": "A", "text": "about" }] })).unwrap();
        assert_eq!(s.text.rich.text, "https://a.example");
        // A shared message is a quote.
        let s = read(json!({ "text": "see", "attachments": [{ "is_share": true, "is_msg_unfurl": true, "from_url": "https://acme.slack.com/archives/C1/p1", "author_name": "Bo", "text": "the *plan*" }] })).unwrap();
        assert_eq!(s.text.rich.to_plain(), "see\n> Bo\n> the plan");
        // A bot's card.
        let s = read(json!({ "subtype": "bot_message", "bot_id": "B1", "text": "", "attachments": [{ "title": "Build", "title_link": "https://ci.example", "text": "ok", "fields": [{ "title": "Branch", "value": "main" }] }] })).unwrap();
        assert_eq!(s.text.rich.text, "Build\nok\nBranch: main");
        // An old kind of card, with its buttons.
        let s = read(json!({ "bot_id": "B1", "text": "", "attachments": [{ "text": "Ship it?", "actions": [{ "type": "button", "text": "Yes" }, { "type": "button", "text": "Logs", "url": "https://ci.example" }] }] })).unwrap();
        assert_eq!(s.text.rich.text, "Ship it?\n[Yes] · Logs");
    }
}
