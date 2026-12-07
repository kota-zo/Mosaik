//! More of WhatsApp: the lines about pinned and kept messages, live locations that move,
//! group invites joined from a card or a link, contacts sent as cards, the link preview of a
//! sent text, and the history of a channel (newsletter).

use std::time::Duration;

use rusqlite::params;
use serde_json::{Value, json};
use whatsapp_rust::prelude::{Jid, SendRequest, wa};

use super::{Incoming, NET, Wa, cards, err};
use crate::engine::EngineError;
use crate::inbox::{Inbox, ME, NewMessage};

/// Messages of a channel asked for at once.
const CHANNEL_PAGE: u32 = 50;

/// How long a live location is looked for to move it (WhatsApp shares one for 8 hours at most).
const LIVE_WINDOW_MS: i64 = 12 * 3600 * 1000;

impl Wa {
    /// A line in the chat about another message (pinned, kept): the app links it to that one.
    pub(super) fn notice_about(&self, room: &str, m: &Incoming, body: &str, target: &str) {
        let mut content = json!({ "msgtype": "m.notice", "body": body });
        if let Some(ev) = self.inbox.event_of(room, target) {
            content["m.relates_to"] = json!({ "m.in_reply_to": { "event_id": ev } });
        }
        self.inbox.add_message(NET, NewMessage {
            room,
            remote_id: m.id,
            remote_sender: if m.from_me { "" } else { m.sender },
            mine: m.from_me,
            ts: m.ts,
            content,
            status: "sent",
            live: false, // no notification for a line like this
        });
    }

    /// A newer position of a live location: the message of that sharing (`room`, or any chat
    /// when the update came to everyone at once) moves there. False: no sharing of this person
    /// is going on here, the content is a new message.
    pub(super) fn live_moved(&self, room: Option<&str>, sender: &str, from_me: bool, ts: i64, update: &Value) -> bool {
        let senders: Vec<String> = if from_me {
            vec![ME.to_string()]
        } else {
            std::iter::once(sender.to_string()).chain(self.alias(sender)).map(|j| Inbox::user_id(NET, &super::identity::bare_jid(&j))).collect()
        };
        let login = self.login();
        let found: Option<(String, String, String)> = {
            let db = self.inbox.db();
            let mut best = None;
            for s in &senders {
                let row = db
                    .query_row(
                        "SELECT e.room_id, m.remote_id, e.content FROM event e JOIN rs_message m ON m.event_id=e.event_id JOIN room r ON r.room_id=e.room_id
                         WHERE r.network=?1 AND r.login_id=?2 AND (?3='' OR e.room_id=?3) AND e.sender=?4 AND e.ts<=?5 AND e.ts>?5-?6
                           AND json_extract(e.content, '$.\"com.omnichat.live_location\"') IS NOT NULL
                         ORDER BY e.ts DESC LIMIT 1",
                        params![NET, login, room.unwrap_or_default(), s, ts, LIVE_WINDOW_MS],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .ok();
                if row.is_some() {
                    best = row;
                    break;
                }
            }
            best
        };
        let Some((room, remote, shown)) = found else { return false };
        let shown: Value = serde_json::from_str(&shown).unwrap_or(Value::Null);
        if cards::live_seq(update) <= cards::live_seq(&shown) {
            return false;
        }
        self.inbox.update_content(&room, &remote, |c| cards::update_live(c, update));
        true
    }

    // ---- Group invites ----

    /// Joins the group of an invite card (its "com.omnichat.wa_invite"): (the group's room,
    /// whether an admin still has to approve).
    pub async fn join_invite(&self, invite: &Value) -> Result<(String, bool), EngineError> {
        let client = self.client()?;
        let group = Self::jid(invite["group"].as_str().unwrap_or_default())?;
        let admin = Self::jid(invite["admin"].as_str().unwrap_or_default())?;
        let code = invite["code"].as_str().filter(|c| !c.is_empty()).ok_or_else(|| err("this invite has no code"))?;
        let res = client.groups().join_with_invite_v4(group, code, invite["expiration"].as_i64().unwrap_or(0), admin).await.map_err(err)?;
        Ok(self.joined(res, invite["name"].as_str().unwrap_or_default()))
    }

    /// Joins a group from its invite link (or code).
    pub async fn join_link(&self, link: &str) -> Result<(String, bool), EngineError> {
        let client = self.client()?;
        let code = cards::invite_link_code(link).unwrap_or_else(|| link.trim().to_string());
        let res = client.groups().join_with_invite_code(&code).await.map_err(err)?;
        Ok(self.joined(res, ""))
    }

    fn joined(&self, res: whatsapp_rust::JoinGroupResult, name: &str) -> (String, bool) {
        match res {
            whatsapp_rust::JoinGroupResult::Joined(jid) => (self.room(&jid.to_non_ad_string(), true, name).unwrap_or_default(), false),
            whatsapp_rust::JoinGroupResult::PendingApproval(_) => (String::new(), true),
        }
    }

    // ---- Contacts ----

    /// Sends a contact card (`vcard`: see cards::build_vcard).
    pub async fn send_contact(&self, portal: &str, name: &str, vcard: &str) -> Result<String, EngineError> {
        let client = self.client()?;
        let jid = Self::jid(portal)?;
        let mut c = wa::message::ContactMessage::default();
        c.display_name = Some(name.to_string());
        c.vcard = Some(vcard.to_string());
        let mut proto = wa::Message::default();
        proto.contact_message = c.into();
        let sent = client.send(SendRequest::new(&jid, proto)).await.map_err(err)?;
        Ok(sent.message_id.to_string())
    }

    // ---- Link previews ----

    /// Whether texts sent here get a link preview (on unless the setting says "0").
    pub(super) fn previews_on(&self) -> bool {
        self.inbox.setting("wa.link_previews").as_deref() != Some("0")
    }

    // ---- Channels ----

    /// Older messages of a channel, asked of the server page by page (the oldest one's server
    /// ID is where the next page starts; "" once the channel's start is reached).
    pub(super) async fn channel_older(&self, room: &str, chat: &str) -> Result<(), EngineError> {
        let key = format!("wa.channel.{room}");
        let before = match self.inbox.setting(&key) {
            Some(s) if s.is_empty() => return Ok(()),
            Some(s) => s.parse::<u64>().ok(),
            None => None,
        };
        let client = self.client()?;
        let jid: Jid = Self::jid(chat)?;
        let page = client.newsletter().get_messages(jid, CHANNEL_PAGE, before).await.map_err(err)?;
        self.channel_page(room, chat, &page);
        Ok(())
    }

    pub(super) fn channel_page(&self, room: &str, chat: &str, page: &[whatsapp_rust::features::NewsletterMessage]) {
        for nm in page {
            // A post its admins took back: nothing to show.
            if matches!(nm.edit, wacore::types::message::EditAttribute::AdminRevoke) {
                continue;
            }
            let Some(msg) = nm.message.as_ref() else { continue };
            let id = nm.message_id.as_ref().map(|i| i.to_string()).unwrap_or_else(|| nm.server_id.to_string());
            self.ingest(Incoming { chat, id: &id, sender: chat, from_me: nm.is_sender, group: false, push_name: "", ts: nm.timestamp as i64 * 1000, message: msg, live: false });
        }
        let oldest = page.iter().map(|m| m.server_id).min();
        self.inbox.set_setting(&format!("wa.channel.{room}"), &oldest.filter(|_| page.len() as u32 >= CHANNEL_PAGE).map(|o| o.to_string()).unwrap_or_default());
        self.inbox.emit("room", room, "", NET, None);
    }
}

/// A web page's preview, for a sent text: (title, description, JPEG thumbnail).
pub(super) async fn fetch_preview(url: &str) -> Option<(String, String, Option<Vec<u8>>)> {
    // Redirects followed to public addresses only, as the first one.
    let redirects = reqwest::redirect::Policy::custom(|a| {
        if a.previous().len() >= 5 || !public_url(a.url().as_str()) { a.stop() } else { a.follow() }
    });
    // Names are resolved to public addresses only: a public-looking name that points to this
    // phone or its local network gets nothing.
    let http = reqwest::Client::builder().timeout(Duration::from_secs(6)).redirect(redirects).dns_resolver(std::sync::Arc::new(PublicOnly)).build().ok()?;
    let page = get_limited(&http, url, 512 * 1024, "text/html").await?;
    let html = String::from_utf8_lossy(&page);
    let (title, description, image) = page_meta(&html);
    if title.is_empty() && description.is_empty() {
        return None;
    }
    let thumb = match image.map(|i| absolute(url, &i)) {
        Some(img) => get_limited(&http, &img, 3 * 1024 * 1024, "image/").await.and_then(|b| thumbnail(&b)),
        None => None,
    };
    Some((title, description, thumb))
}

/// Whether an address is on the public internet (not this phone, its local network, the
/// carrier's shared space, link-local or multicast).
fn ip_public(ip: std::net::IpAddr) -> bool {
    use std::net::IpAddr;
    let v4 = |v: std::net::Ipv4Addr| {
        !(v.is_private() || v.is_loopback() || v.is_link_local() || v.is_unspecified() || v.is_broadcast() || v.is_multicast() || v.octets()[0] == 100 && (64..128).contains(&v.octets()[1]) || v.octets()[0] == 0)
    };
    match ip {
        IpAddr::V4(v) => v4(v),
        IpAddr::V6(v) => {
            let s = v.segments()[0];
            !(v.is_loopback() || v.is_unspecified() || v.is_multicast() || (s & 0xfe00) == 0xfc00 || (s & 0xffc0) == 0xfe80)
                && v.to_ipv4_mapped().is_none_or(v4)
                // NAT64 (64:ff9b::/96) carries an IPv4 address too.
                && !(v.segments()[..6] == [0x64, 0xff9b, 0, 0, 0, 0] && !v4(std::net::Ipv4Addr::from((u32::from(v.segments()[6]) << 16) | u32::from(v.segments()[7]))))
        }
    }
}

/// A resolver that keeps the public addresses of a name only (a public-looking name can point
/// to 127.0.0.1 or the router).
struct PublicOnly;

impl reqwest::dns::Resolve for PublicOnly {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let host = name.as_str().to_string();
        Box::pin(async move {
            let found: Vec<std::net::SocketAddr> = tokio::net::lookup_host((host.as_str(), 0)).await?.filter(|a| ip_public(a.ip())).collect();
            if found.is_empty() {
                return Err("no public address".into());
            }
            Ok(Box::new(found.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

/// Whether a link points to the public web: not this phone, its local network (a router's
/// page would go out in the preview), nor a name only that network knows. A name that
/// resolves to such an address is refused by [`PublicOnly`] when it is fetched.
fn public_url(url: &str) -> bool {
    use std::net::IpAddr;
    let Ok(u) = reqwest::Url::parse(url) else { return false };
    if !matches!(u.scheme(), "http" | "https") || !u.username().is_empty() {
        return false;
    }
    let Some(host) = u.host_str() else { return false };
    match host.trim_start_matches('[').trim_end_matches(']').parse::<IpAddr>() {
        Ok(ip) => ip_public(ip),
        Err(_) => {
            let d = host.trim_end_matches('.').to_ascii_lowercase();
            d.contains('.') && ![".local", ".localhost", ".internal", ".lan", ".home", ".arpa"].iter().any(|s| d.ends_with(s))
        }
    }
}

async fn get_limited(http: &reqwest::Client, url: &str, max: usize, kind: &str) -> Option<Vec<u8>> {
    if !public_url(url) {
        return None;
    }
    let mut res = http.get(url).header("Accept-Language", crate::client_id::accept_language()).send().await.ok()?.error_for_status().ok()?;
    let ctype = res.headers().get(reqwest::header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or_default().to_ascii_lowercase();
    if !ctype.starts_with(kind) {
        return None;
    }
    let mut out = Vec::new();
    while let Ok(Some(chunk)) = res.chunk().await {
        out.extend_from_slice(&chunk);
        if out.len() >= max {
            break;
        }
    }
    Some(out)
}

/// A small JPEG of a picture (at most 300 pixels a side), as WhatsApp puts in a preview.
fn thumbnail(data: &[u8]) -> Option<Vec<u8>> {
    // A page's picture comes from anyone: a small file may claim a huge size.
    let mut reader = image::ImageReader::new(std::io::Cursor::new(data)).with_guessed_format().ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8000);
    limits.max_image_height = Some(8000);
    limits.max_alloc = Some(128 << 20);
    reader.limits(limits);
    let img = reader.decode().ok()?.thumbnail(300, 300).to_rgb8();
    let mut out = std::io::Cursor::new(Vec::new());
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 70).encode_image(&img).ok()?;
    Some(out.into_inner())
}

fn absolute(page: &str, link: &str) -> String {
    if link.starts_with("http://") || link.starts_with("https://") {
        return link.to_string();
    }
    let scheme = page.split("://").next().unwrap_or("https");
    if let Some(rest) = link.strip_prefix("//") {
        return format!("{scheme}://{rest}");
    }
    let after = page.split_once("://").map(|(_, r)| r).unwrap_or(page);
    let host = after.split(['/', '?', '#']).next().unwrap_or_default();
    if link.starts_with('/') {
        format!("{scheme}://{host}{link}")
    } else {
        let dir = page.rsplit_once('/').map(|(d, _)| d).filter(|d| d.len() > scheme.len() + 3).unwrap_or(page);
        format!("{dir}/{link}")
    }
}

/// The title, description and picture a page gives for previews (Open Graph first, then its
/// title and description).
pub(super) fn page_meta(html: &str) -> (String, String, Option<String>) {
    let head = &html[..html.len().min(html.find("</head>").unwrap_or(html.len()))];
    let lower = head.to_ascii_lowercase();
    let mut metas: Vec<(String, String)> = vec![];
    let mut at = 0;
    while let Some(i) = lower[at..].find("<meta") {
        let start = at + i;
        let end = lower[start..].find('>').map(|e| start + e).unwrap_or(lower.len());
        let tag = &head[start..end];
        let key = attr(tag, "property").or_else(|| attr(tag, "name")).unwrap_or_default().to_ascii_lowercase();
        if let Some(v) = attr(tag, "content") {
            metas.push((key, entities(&v)));
        }
        at = end;
    }
    let get = |keys: &[&str]| keys.iter().find_map(|k| metas.iter().find(|(m, v)| m == k && !v.trim().is_empty()).map(|(_, v)| v.trim().to_string()));
    let title = get(&["og:title", "twitter:title"]).or_else(|| {
        let s = lower.find("<title")?;
        let open = s + lower[s..].find('>')? + 1;
        let close = open + lower[open..].find("</title>")?;
        Some(entities(head[open..close].trim()))
    });
    let description = get(&["og:description", "twitter:description", "description"]);
    let image = get(&["og:image", "og:image:url", "twitter:image"]);
    (title.unwrap_or_default().chars().take(200).collect(), description.unwrap_or_default().chars().take(300).collect(), image)
}

/// An attribute's value in a tag (quoted with " or ').
fn attr(tag: &str, name: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let mut from = 0;
    while let Some(i) = lower[from..].find(name) {
        let at = from + i;
        let before_ok = at > 0 && lower.as_bytes()[at - 1].is_ascii_whitespace();
        let rest = lower[at + name.len()..].trim_start();
        if before_ok && rest.starts_with('=') {
            let vstart = tag.len() - rest.len() + 1;
            let v = tag[vstart..].trim_start();
            let q = v.chars().next()?;
            if q == '"' || q == '\'' {
                return v[1..].find(q).map(|e| v[1..1 + e].to_string());
            }
            return Some(v.split(|c: char| c.is_whitespace() || c == '/').next().unwrap_or_default().to_string());
        }
        from = at + name.len();
    }
    None
}

fn entities(s: &str) -> String {
    s.replace("&quot;", "\"").replace("&#39;", "'").replace("&#x27;", "'").replace("&apos;", "'").replace("&lt;", "<").replace("&gt;", ">").replace("&nbsp;", " ").replace("&amp;", "&")
}

#[cfg(test)]
mod tests {
    #[test]
    fn previews_only_of_the_public_web() {
        use super::public_url;
        assert!(public_url("https://example.com/a"));
        assert!(public_url("http://93.184.216.34/"));
        for bad in ["http://192.168.1.1/", "http://10.0.0.5:8080/", "http://127.0.0.1/", "http://169.254.169.254/latest", "http://[::1]/", "http://[fd00::1]/", "http://router.local/", "http://localhost/", "http://intranet/", "file:///etc/passwd", "https://user@example.com/", "http://100.64.0.1/"] {
            assert!(!public_url(bad), "{bad}");
        }
    }

    use super::*;
    use std::sync::{Arc, Mutex};

    use crate::inbox::ChangeListener;

    struct Sink(Mutex<Vec<String>>);
    impl ChangeListener for Sink {
        fn on_change(&self, change_json: String) {
            self.0.lock().unwrap().push(change_json);
        }
    }

    fn setup(tag: &str) -> (std::path::PathBuf, Arc<Inbox>, Wa) {
        let dir = std::env::temp_dir().join(format!("omni-wa-extras-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let inbox = Arc::new(Inbox::open(&dir, Arc::new(Sink(Mutex::new(vec![])))).unwrap());
        inbox.set_setting("wa.me", "33600000000@s.whatsapp.net");
        let wa = Wa::new(inbox.clone(), dir.clone(), 0);
        (dir, inbox, wa)
    }

    fn incoming<'a>(chat: &'a str, id: &'a str, sender: &'a str, ts: i64, m: &'a wa::Message) -> Incoming<'a> {
        Incoming { chat, id, sender, from_me: false, group: false, push_name: "", ts, message: m, live: false }
    }

    fn content_of(inbox: &Inbox, room: &str, remote: &str) -> Value {
        let ev = inbox.event_of(room, remote).unwrap();
        let c: String = inbox.db().query_row("SELECT content FROM event WHERE event_id=?", [ev], |r| r.get(0)).unwrap();
        serde_json::from_str(&c).unwrap()
    }

    #[test]
    fn pins_and_keeps_are_lines_linked_to_their_message() {
        let (dir, inbox, wa) = setup("pin");
        let chat = "41790000001@s.whatsapp.net";
        let mut text = wa::Message::default();
        text.conversation = Some("*hello* there".into());
        wa.ingest(incoming(chat, "M1", chat, 1_000, &text));
        let room = wa.room_of(chat).unwrap();
        // Formatting: plain body, HTML beside it.
        let c = content_of(&inbox, &room, "M1");
        assert_eq!((c["body"].as_str(), c["formatted_body"].as_str()), (Some("hello there"), Some("<b>hello</b> there")));
        let mut key = wa::MessageKey::default();
        key.id = Some("M1".into());
        let mut pin = wa::message::PinInChatMessage::default();
        pin.key = key.clone().into();
        pin.r#type = Some(wa::message::pin_in_chat_message::Type::PIN_FOR_ALL);
        let mut m = wa::Message::default();
        m.pin_in_chat_message = pin.into();
        wa.ingest(incoming(chat, "M2", chat, 2_000, &m));
        let c = content_of(&inbox, &room, "M2");
        assert_eq!((c["msgtype"].as_str(), c["body"].as_str()), (Some("m.notice"), Some("Pinned a message")));
        assert_eq!(c["m.relates_to"]["m.in_reply_to"]["event_id"].as_str(), inbox.event_of(&room, "M1").as_deref());
        let mut keep = wa::message::KeepInChatMessage::default();
        keep.key = key.into();
        keep.keep_type = Some(wa::KeepType::UNDO_KEEP_FOR_ALL);
        let mut m = wa::Message::default();
        m.keep_in_chat_message = keep.into();
        wa.ingest(incoming(chat, "M3", chat, 3_000, &m));
        assert_eq!(content_of(&inbox, &room, "M3")["body"], "Unkept a message");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn live_location_moves_in_place() {
        let (dir, inbox, wa) = setup("live");
        let chat = "41790000002@s.whatsapp.net";
        let live = |seq: i64, lat: f64| {
            let mut l = wa::message::LiveLocationMessage::default();
            l.degrees_latitude = Some(lat);
            l.degrees_longitude = Some(6.0);
            l.sequence_number = Some(seq);
            let mut m = wa::Message::default();
            m.live_location_message = l.into();
            m
        };
        let (a, b, c) = (live(1, 46.0), live(2, 46.5), live(3, 47.0));
        wa.ingest(incoming(chat, "L1", chat, 1_000_000, &a));
        let room = wa.room_of(chat).unwrap();
        // A newer position in the chat: the same message moves, no new one.
        wa.ingest(incoming(chat, "L2", chat, 1_060_000, &b));
        assert!(inbox.event_of(&room, "L2").is_none());
        assert_eq!(content_of(&inbox, &room, "L1")["geo_uri"], "geo:46.5,6");
        // Sent to everyone it is shared with at once.
        wa.ingest(incoming("location@broadcast", "L3", chat, 1_120_000, &c));
        assert_eq!(content_of(&inbox, &room, "L1")["geo_uri"], "geo:47,6");
        // A new sharing (its numbers start again): a new message.
        let d = live(1, 10.0);
        wa.ingest(incoming(chat, "L4", chat, 1_200_000, &d));
        assert!(inbox.event_of(&room, "L4").is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn invites_name_who_invites() {
        let (dir, inbox, wa) = setup("invite");
        let chat = "41790000003@s.whatsapp.net";
        let mut g = wa::message::GroupInviteMessage::default();
        g.group_jid = Some("120363000000000001@g.us".into());
        g.invite_code = Some("Code123456".into());
        g.group_name = Some("Club".into());
        let mut m = wa::Message::default();
        m.group_invite_message = g.into();
        wa.ingest(incoming(chat, "I1", chat, 5_000, &m));
        let room = wa.room_of(chat).unwrap();
        let c = content_of(&inbox, &room, "I1");
        assert_eq!((c["com.omnichat.wa_invite"]["admin"].as_str(), c["com.omnichat.wa_invite"]["code"].as_str()), (Some(chat), Some("Code123456")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn channel_pages() {
        let (dir, inbox, wa) = setup("channel");
        let chat = "120363000000000002@newsletter";
        let mk = |server_id: u64, text: &str| {
            let mut m = wa::Message::default();
            m.conversation = Some(text.into());
            whatsapp_rust::features::NewsletterMessage::builder()
                .server_id(server_id)
                .timestamp(1_700_000_000 + server_id)
                .message_type(whatsapp_rust::features::NewsletterMessageType::Text)
                .is_sender(false)
                .edit(wacore::types::message::EditAttribute::Empty)
                .is_wamo_sub(false)
                .message(m)
                .build()
        };
        let page: Vec<_> = (0..CHANNEL_PAGE as u64).map(|i| mk(200 + i, "news")).collect();
        // A channel's room, as a live message would make it.
        let room = wa.room(chat, false, "Channel").unwrap();
        wa.channel_page(&room, chat, &page);
        assert_eq!(crate::older::count(&inbox, &room), CHANNEL_PAGE as i64);
        assert_eq!(inbox.setting(&format!("wa.channel.{room}")).as_deref(), Some("200"));
        // A short page: the start of the channel.
        wa.channel_page(&room, chat, &[mk(150, "first")]);
        assert_eq!(inbox.setting(&format!("wa.channel.{room}")).as_deref(), Some(""));
        assert!(inbox.event_of(&room, "150").is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn page_previews() {
        let html = r#"<html><head><title>Plain &amp; simple</title>
            <meta property="og:title" content="A &quot;great&quot; page">
            <meta name="description" content='Read this'>
            <meta property="og:image" content="/img/a.png" />
            </head><body><meta property="og:title" content="not this"></body></html>"#;
        let (t, d, i) = page_meta(html);
        assert_eq!((t.as_str(), d.as_str(), i.as_deref()), ("A \"great\" page", "Read this", Some("/img/a.png")));
        let (t, _, i) = page_meta("<head><TITLE>Only a title</TITLE></head>");
        assert_eq!((t.as_str(), i), ("Only a title", None));
        assert_eq!(absolute("https://ex.org/a/b?c", "/img/a.png"), "https://ex.org/img/a.png");
        assert_eq!(absolute("https://ex.org/a/b", "//cdn.ex.org/x.jpg"), "https://cdn.ex.org/x.jpg");
        assert_eq!(absolute("https://ex.org/a/b", "x.jpg"), "https://ex.org/a/x.jpg");
        let png = {
            let img = image::RgbImage::from_pixel(600, 400, image::Rgb([200, 10, 10]));
            let mut out = std::io::Cursor::new(Vec::new());
            img.write_to(&mut out, image::ImageFormat::Png).unwrap();
            out.into_inner()
        };
        let jpeg = thumbnail(&png).unwrap();
        let back = image::load_from_memory(&jpeg).unwrap();
        assert_eq!((back.width(), back.height()), (300, 200));
    }
}
