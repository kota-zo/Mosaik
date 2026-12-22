//! Slack's texts: its markup ("mrkdwn": `*bold*`, `<@U…>`, `<https://…|label>`) and its
//! "blocks" (rich text, and the cards bots send) read into spans; the composer's text written
//! as the rich text Slack's own client sends.

use serde_json::{Value, json};

use crate::richtext::{Rich, Span, Style};

use super::emoji;

/// What the IDs in a text stand for, asked from the workspace's state.
pub struct Names<'a> {
    pub user: &'a dyn Fn(&str) -> String,
    pub channel: &'a dyn Fn(&str) -> Option<String>,
    pub group: &'a dyn Fn(&str) -> Option<String>,
    /// A workspace's own emoji: its picture's address, or the emoji it is another name of.
    pub emoji: &'a dyn Fn(&str) -> Option<String>,
    /// The message's own address on Slack ("" when not known): where its buttons work.
    pub open: &'a str,
}

/// What a text written here can name in its workspace.
pub struct Here<'a> {
    /// Whether an emoji has this name there.
    pub emoji: &'a dyn Fn(&str) -> bool,
    /// The ID of the channel with this name.
    pub channel: &'a dyn Fn(&str) -> Option<String>,
}

/// A text read for the app.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Text {
    pub rich: Rich,
    /// The workspace's own emoji in it: (":name:", picture).
    pub emojis: Vec<(String, String)>,
}

impl Text {
    pub fn is_empty(&self) -> bool {
        self.rich.text.trim().is_empty()
    }

    fn append(&mut self, other: Text) {
        let base = self.rich.text.len();
        self.rich.text.push_str(&other.rich.text);
        self.rich.spans.extend(other.rich.spans.into_iter().map(|s| Span { start: s.start + base, end: s.end + base, style: s.style }));
        for e in other.emojis {
            if !self.emojis.contains(&e) {
                self.emojis.push(e);
            }
        }
    }

    /// Adds a paragraph on a line of its own.
    pub fn line(&mut self, other: Text) {
        if other.is_empty() {
            return;
        }
        if !self.rich.text.is_empty() && !self.rich.text.ends_with('\n') {
            self.rich.text.push('\n');
        }
        self.append(other);
    }

    pub fn plain(s: &str) -> Text {
        Text { rich: Rich::plain(s), emojis: vec![] }
    }

    fn styled(s: &str, style: Style) -> Text {
        Text { rich: Rich { text: s.to_string(), spans: vec![Span { start: 0, end: s.len(), style }] }, emojis: vec![] }
    }

    fn trim_end(&mut self) {
        let end = self.rich.text.trim_end().len();
        self.rich.text.truncate(end);
        self.rich.spans.retain_mut(|s| {
            s.end = s.end.min(end);
            s.start < end
        });
    }
}

/// Replaces `text[start..end]`, the spans following.
fn replace(r: &mut Rich, start: usize, end: usize, new: &str) {
    r.text.replace_range(start..end, new);
    let moved = |p: usize| {
        if p >= end {
            p - (end - start) + new.len()
        } else if p > start {
            start
        } else {
            p
        }
    };
    for s in r.spans.iter_mut() {
        s.start = moved(s.start);
        s.end = moved(s.end);
    }
}

pub fn unescape(s: &str) -> String {
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&")
}

pub fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// An address a message may open: the web, an e-mail, a phone number.
pub fn opens(url: &str) -> bool {
    let u = url.trim_start().to_ascii_lowercase();
    ["https://", "http://", "mailto:", "tel:"].iter().any(|s| u.starts_with(s))
}

/// A text that opens an address, when it is one a message may open.
fn linked(label: &str, url: &str) -> Text {
    if opens(url) { Text::styled(label, Style::Link(url.to_string())) } else { Text::plain(label) }
}

/// What a `<…>` of the markup shows, and the address it opens.
fn token(inner: &str, names: &Names) -> (String, Option<String>) {
    let (target, label) = match inner.split_once('|') {
        Some((t, l)) => (t, Some(unescape(l)).filter(|l| !l.is_empty())),
        None => (inner, None),
    };
    if let Some(user) = target.strip_prefix('@') {
        let name = (names.user)(user);
        return (format!("@{}", if name.is_empty() { label.unwrap_or_else(|| user.to_string()) } else { name }), None);
    }
    if let Some(channel) = target.strip_prefix('#') {
        return (format!("#{}", (names.channel)(channel).or(label).unwrap_or_else(|| "channel".into())), None);
    }
    if let Some(special) = target.strip_prefix('!') {
        if let Some(group) = special.strip_prefix("subteam^") {
            let handle = (names.group)(group).or(label).unwrap_or_else(|| "group".into());
            return (format!("@{}", handle.trim_start_matches('@')), None);
        }
        // "<!date^…|fallback>": the fallback is written for that.
        if special.starts_with("date^") {
            return (label.unwrap_or_default(), None);
        }
        return (format!("@{}", label.as_deref().unwrap_or(special).trim_start_matches('@')), None);
    }
    let url = unescape(target);
    let shown = label.unwrap_or_else(|| url.strip_prefix("mailto:").or(url.strip_prefix("tel:")).unwrap_or(&url).to_string());
    // A bare web address is a link already for the app.
    let link = (shown != url && opens(&url)).then_some(url);
    (shown, link)
}

const FIRST: u32 = 0xE000;
const LAST: u32 = 0xF8FF;

/// Slack's markup as spans.
pub fn from_mrkdwn(raw: &str, names: &Names) -> Text {
    // What the markers' reader must not look into (names, links, and "|" and "[", which are
    // only text on Slack) is held by characters of the private use area while it reads.
    let mut held: Vec<(String, Option<String>)> = vec![];
    let mut s = String::with_capacity(raw.len());
    let hold = |s: &mut String, held: &mut Vec<(String, Option<String>)>, what: (String, Option<String>)| {
        match char::from_u32(FIRST + held.len() as u32).filter(|c| *c as u32 <= LAST) {
            Some(c) => {
                s.push(c);
                held.push(what);
            }
            None => s.push_str(&what.0),
        }
    };
    let mut rest = raw;
    while let Some(c) = rest.chars().next() {
        if c == '<'
            && let Some(end) = rest.find('>')
            && !rest[1..end].contains(['<', '\n'])
            && end > 1
        {
            let what = token(&rest[1..end], names);
            hold(&mut s, &mut held, what);
            rest = &rest[end + 1..];
            continue;
        }
        if matches!(c, '|' | '[') || (FIRST..=LAST).contains(&(c as u32)) {
            hold(&mut s, &mut held, (c.to_string(), None));
        } else {
            s.push(c);
        }
        rest = &rest[c.len_utf8()..];
    }
    // ">text": a quote on Slack without the space the markers want.
    let s = unescape(&s.split('\n').map(|l| match l.strip_prefix("&gt;") {
        Some(r) if !r.starts_with(' ') && !r.starts_with("&gt;") => format!("&gt; {r}"),
        _ => l.to_string(),
    }).collect::<Vec<_>>().join("\n"));
    let mut rich = crate::richtext::markers_to_rich(&s);
    while let Some((at, c)) = rich.text.char_indices().find(|(_, c)| {
        let n = *c as u32;
        n >= FIRST && ((n - FIRST) as usize) < held.len()
    }) {
        let (shown, link) = &held[(c as u32 - FIRST) as usize];
        // What a held character stood for can itself be one of the text (kept as it is).
        let shown: String = shown.chars().map(|c| if (FIRST..=LAST).contains(&(c as u32)) { '\u{fffd}' } else { c }).collect();
        replace(&mut rich, at, at + c.len_utf8(), &shown);
        if let Some(url) = link {
            rich.spans.push(Span { start: at, end: at + shown.len(), style: Style::Link(url.clone()) });
        }
    }
    with_emoji(rich, names)
}

/// The ":name:" that starts at `start`: where it ends, and the name with its skin tone
/// ("wave::skin-tone-3").
fn emoji_at(text: &str, start: usize) -> Option<(usize, String)> {
    let after = text[start..].strip_prefix(':')?;
    let len = after.find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '+' | '\'') || (!c.is_ascii() && c.is_alphanumeric()))).unwrap_or(after.len());
    if len == 0 || !after[len..].starts_with(':') {
        return None;
    }
    let mut end = start + 1 + len + 1;
    let mut name = after[..len].to_string();
    if let Some(t) = text[end..].strip_prefix(":skin-tone-")
        && let Some(n) = t.chars().next().filter(char::is_ascii_digit)
        && t[1..].starts_with(':')
    {
        name = format!("{name}::skin-tone-{n}");
        end += ":skin-tone-".len() + 2;
    }
    Some((end, name))
}

/// The ":name:" of a text as emoji (not in code), the workspace's own kept as they are and
/// listed.
fn with_emoji(mut rich: Rich, names: &Names) -> Text {
    let mut emojis: Vec<(String, String)> = vec![];
    let mut from = 0;
    while let Some(i) = rich.text[from..].find(':') {
        let start = from + i;
        let Some((end, name)) = emoji_at(&rich.text, start) else {
            from = start + 1;
            continue;
        };
        let in_code = rich.spans.iter().any(|s| matches!(s.style, Style::Code | Style::Pre(_)) && s.start <= start && end <= s.end);
        if in_code {
            from = end;
            continue;
        }
        let own = if emoji::emoji_of(&name).is_none() { (names.emoji)(&name) } else { None };
        if let Some(e) = emoji::emoji_of(&name).or_else(|| own.clone().filter(|o| !o.starts_with("https://"))) {
            replace(&mut rich, start, end, &e);
            from = start + e.len();
        } else if let Some(url) = own {
            let t = rich.text[start..end].to_string();
            if !emojis.iter().any(|(x, _)| *x == t) {
                emojis.push((t, url));
            }
            from = end;
        } else {
            // The closing colon can open the next name.
            from = end - 1;
        }
    }
    Text { rich, emojis }
}

/// One element of a rich text line.
fn inline(e: &Value, names: &Names) -> Text {
    let s = |k: &str| e[k].as_str().unwrap_or_default();
    let mut t = match s("type") {
        "text" => Text::plain(s("text")),
        "link" => {
            let url = s("url");
            match e["text"].as_str().filter(|t| !t.is_empty() && *t != url) {
                Some(label) => linked(label, url),
                None => Text::plain(url),
            }
        }
        "user" => Text::plain(&token(&format!("@{}", s("user_id")), names).0),
        "channel" => Text::plain(&token(&format!("#{}", s("channel_id")), names).0),
        "usergroup" => Text::plain(&token(&format!("!subteam^{}", s("usergroup_id")), names).0),
        "broadcast" => Text::plain(&format!("@{}", s("range"))),
        "emoji" => {
            let name = s("name");
            let own = || (names.emoji)(name);
            match e["unicode"].as_str().and_then(emoji::from_code_points).or_else(|| emoji::emoji_of(name)).or_else(|| own().filter(|o| !o.starts_with("https://"))) {
                Some(c) => Text::plain(&c),
                None => {
                    let shown = format!(":{name}:");
                    let mut t = Text::plain(&shown);
                    t.emojis.extend(own().map(|u| (shown, u)));
                    t
                }
            }
        }
        "color" => Text::plain(s("value")),
        "date" => Text::plain(s("fallback")),
        "team" => Text::plain(s("team_id")),
        // Mentions of a message or of a file, and what comes later: their words, else their link.
        _ => Text::plain(e["text"].as_str().filter(|t| !t.is_empty()).unwrap_or_else(|| s("url"))),
    };
    let end = t.rich.text.len();
    if end > 0 {
        for (key, style) in [("bold", Style::Bold), ("italic", Style::Italic), ("strike", Style::Strike), ("underline", Style::Underline), ("code", Style::Code)] {
            if e["style"][key].as_bool() == Some(true) {
                t.rich.spans.insert(0, Span { start: 0, end, style });
            }
        }
    }
    t
}

fn line_of(e: &Value, names: &Names) -> Text {
    let mut t = Text::default();
    for x in e["elements"].as_array().into_iter().flatten() {
        t.append(inline(x, names));
    }
    // Neighbours with the same style are one span ("*a <@U1> b*" comes in three pieces).
    let mut spans: Vec<Span> = vec![];
    for s in std::mem::take(&mut t.rich.spans) {
        match spans.iter_mut().find(|p| p.end == s.start && p.style == s.style && !matches!(s.style, Style::Link(_))) {
            Some(p) => p.end = s.end,
            None => spans.push(s),
        }
    }
    t.rich.spans = spans;
    t
}

/// A `rich_text` block.
fn from_rich_text(block: &Value, names: &Names) -> Text {
    let mut out = Text::default();
    for e in block["elements"].as_array().into_iter().flatten() {
        let whole = |t: Text, style: Style| {
            let mut t = t;
            t.trim_end();
            t.rich.spans.insert(0, Span { start: 0, end: t.rich.text.len(), style });
            t
        };
        match e["type"].as_str().unwrap_or_default() {
            "rich_text_preformatted" => {
                let mut t = line_of(e, names);
                t.rich.spans.clear();
                out.line(whole(t, Style::Pre(e["language"].as_str().map(str::to_string))));
            }
            "rich_text_quote" => out.line(whole(line_of(e, names), Style::Quote)),
            "rich_text_list" => {
                let ordered = e["style"].as_str() == Some("ordered");
                let first = e["offset"].as_u64().unwrap_or(0) as u32 + 1;
                let mut list = Text::default();
                for item in e["elements"].as_array().into_iter().flatten() {
                    list.line(whole(line_of(item, names), Style::Item));
                }
                out.line(whole(list, Style::List(ordered.then_some(first))));
            }
            _ => out.line(line_of(e, names)),
        }
    }
    out
}

/// A text object of a card ({type: "mrkdwn" | "plain_text", text}).
fn text_object(o: &Value, names: &Names) -> Text {
    let t = o["text"].as_str().unwrap_or_default();
    if o["type"].as_str() == Some("mrkdwn") { from_mrkdwn(t, names) } else { with_emoji(Rich::plain(t), names) }
}

/// A table's row on one line, its cells apart.
fn table_row(row: &Value, names: &Names) -> Text {
    let mut t = Text::default();
    for (n, cell) in row.as_array().into_iter().flatten().enumerate() {
        if n > 0 {
            t.rich.text.push_str(" | ");
        }
        let mut c = match cell["type"].as_str().unwrap_or_default() {
            "rich_text" => from_rich_text(cell, names),
            _ => Text::plain(&cell["text"].as_str().map(str::to_string).unwrap_or_else(|| if cell["value"].is_number() { cell["value"].to_string() } else { String::new() })),
        };
        c.trim_end();
        // A cell of several lines stays in its row.
        c.rich.text = c.rich.text.replace('\n', " ");
        t.append(c);
    }
    t
}

/// The buttons and menus of a card on one line. One that opens a page is its link; one that
/// acts on an app only works on Slack: its name in brackets opens the message there.
pub fn buttons(list: &Value, names: &Names) -> Text {
    let mut t = Text::default();
    for e in list.as_array().into_iter().flatten() {
        // A menu shows what it is for; an old kind of card gives its button's name as it is.
        let label = [&e["text"]["text"], &e["text"], &e["placeholder"]["text"]].into_iter().find_map(Value::as_str).unwrap_or_default();
        let label = with_emoji(Rich::plain(label), names).rich.text;
        if label.trim().is_empty() {
            continue;
        }
        if !t.rich.text.is_empty() {
            t.rich.text.push_str(" · ");
        }
        t.append(match e["url"].as_str().filter(|u| !u.is_empty()) {
            Some(url) => linked(&label, url),
            None => linked(&format!("[{label}]"), names.open),
        });
    }
    t
}

/// A channel's topic as plain text: its names and links written out.
pub fn plain_topic(raw: &str, names: &Names) -> String {
    let mut out = String::new();
    let mut rest = raw;
    while let Some(i) = rest.find('<') {
        out.push_str(&unescape(&rest[..i]));
        match rest[i..].find('>') {
            Some(n) if n > 1 => {
                out.push_str(&token(&rest[i + 1..i + n], names).0);
                rest = &rest[i + n + 1..];
            }
            _ => {
                out.push('<');
                rest = &rest[i + 1..];
            }
        }
    }
    out.push_str(&unescape(rest));
    with_emoji(Rich::plain(&out), names).rich.text
}

/// A message's blocks: its rich text, or the cards a bot sends. None when nothing in them can
/// be read (the message's `text` is then used).
pub fn from_blocks(blocks: &Value, names: &Names) -> Option<Text> {
    let mut out = Text::default();
    for b in blocks.as_array()? {
        match b["type"].as_str().unwrap_or_default() {
            "rich_text" => out.line(from_rich_text(b, names)),
            "header" => {
                let mut t = text_object(&b["text"], names);
                t.rich.spans.insert(0, Span { start: 0, end: t.rich.text.len(), style: Style::Bold });
                out.line(t);
            }
            "section" => {
                out.line(text_object(&b["text"], names));
                for f in b["fields"].as_array().into_iter().flatten() {
                    out.line(text_object(f, names));
                }
                out.line(buttons(&json!([b["accessory"]]), names));
            }
            "table" => {
                for row in b["rows"].as_array().into_iter().flatten() {
                    out.line(table_row(row, names));
                }
            }
            "video" => {
                let title = b["title"]["text"].as_str().or(b["alt_text"].as_str()).unwrap_or("video");
                out.line(linked(title, b["title_url"].as_str().or(b["video_url"].as_str()).unwrap_or_default()));
                out.line(text_object(&b["description"], names));
            }
            "markdown" => out.line(Text::plain(b["text"].as_str().unwrap_or_default())),
            "context" => {
                let mut t = Text::default();
                for e in b["elements"].as_array().into_iter().flatten().filter(|e| e["type"].as_str() != Some("image")) {
                    if !t.rich.text.is_empty() {
                        t.rich.text.push(' ');
                    }
                    t.append(text_object(e, names));
                }
                out.line(t);
            }
            "image" => {
                let title = b["title"]["text"].as_str().or(b["alt_text"].as_str()).unwrap_or("image");
                if let Some(url) = b["image_url"].as_str() {
                    out.line(linked(title, url));
                }
            }
            "actions" => out.line(buttons(&b["elements"], names)),
            _ => {}
        }
    }
    out.trim_end();
    (!out.is_empty()).then_some(out)
}

/// The people named in a message (its text, its blocks), to know their names before showing it.
pub fn people_in(m: &Value) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    let mut add = |u: &str| {
        if !u.is_empty() && u.bytes().all(|b| b.is_ascii_alphanumeric()) && !out.iter().any(|x| x == u) {
            out.push(u.to_string());
        }
    };
    for (i, _) in m["text"].as_str().unwrap_or_default().match_indices("<@") {
        let rest = &m["text"].as_str().unwrap_or_default()[i + 2..];
        add(rest.split(['>', '|']).next().unwrap_or_default());
    }
    fn walk(v: &Value, add: &mut dyn FnMut(&str)) {
        match v {
            Value::Array(l) => l.iter().for_each(|x| walk(x, add)),
            Value::Object(o) => {
                if o.get("type").and_then(Value::as_str) == Some("user") {
                    add(o.get("user_id").and_then(Value::as_str).unwrap_or_default());
                }
                if let Some(e) = o.get("elements") {
                    walk(e, add);
                }
            }
            _ => {}
        }
    }
    walk(&m["blocks"], &mut add);
    out
}

/// Everyone a message shows by name: also in what it shares or a bot adds beside it (they
/// aren't called by it).
pub fn people_shown(m: &Value) -> Vec<String> {
    let mut out = people_in(m);
    for a in m["attachments"].as_array().into_iter().flatten().take(20) {
        let shared = a["message_blocks"].as_array().into_iter().flatten().map(|b| &b["message"]);
        for u in people_in(a).into_iter().chain(shared.flat_map(people_in)) {
            if !out.contains(&u) {
                out.push(u);
            }
        }
    }
    out
}

/// Whether a message calls the user: by name, by one of their groups, or with everyone.
pub fn calls(m: &Value, me: &str, my_groups: &dyn Fn(&str) -> bool) -> bool {
    let text = m["text"].as_str().unwrap_or_default();
    if people_in(m).iter().any(|u| u == me) || ["<!here", "<!channel", "<!everyone"].iter().any(|t| text.contains(t)) {
        return true;
    }
    if text.match_indices("<!subteam^").any(|(i, t)| my_groups(text[i + t.len()..].split(['>', '|']).next().unwrap_or_default())) {
        return true;
    }
    fn walk(v: &Value, groups: &dyn Fn(&str) -> bool) -> bool {
        match v {
            Value::Array(l) => l.iter().any(|x| walk(x, groups)),
            Value::Object(o) => match o.get("type").and_then(Value::as_str) {
                Some("broadcast") => true,
                Some("usergroup") => groups(o.get("usergroup_id").and_then(Value::as_str).unwrap_or_default()),
                _ => o.get("elements").is_some_and(|e| walk(e, groups)),
            },
            _ => false,
        }
    }
    walk(&m["blocks"], my_groups)
}

// ---- Sending ----

/// Where the web addresses of a text are.
fn urls(text: &str) -> Vec<(usize, usize)> {
    let mut out = vec![];
    let mut from = 0;
    while let Some(i) = text[from..].find("http") {
        let start = from + i;
        let rest = &text[start..];
        from = start + 4;
        if !(rest.starts_with("https://") || rest.starts_with("http://")) || text[..start].chars().next_back().is_some_and(char::is_alphanumeric) {
            continue;
        }
        let len = rest.find(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"')).unwrap_or(rest.len());
        let mut url = rest[..len].trim_end_matches(['.', ',', ';', ':', '!', '?', '\'']);
        if url.ends_with(')') && !url.contains('(') {
            url = url.trim_end_matches(')');
        }
        if url.len() > 8 {
            out.push((start, start + url.len()));
            from = start + url.len();
        }
    }
    out
}

/// One part of a line that goes out as an element of its own.
struct Pick {
    start: usize,
    end: usize,
    element: Value,
}

/// `r.text[from..to]` as rich text elements.
fn elements(r: &Rich, from: usize, to: usize, picks: &[Pick]) -> Vec<Value> {
    let mut cuts: Vec<usize> = vec![from, to];
    for (a, b) in r.spans.iter().map(|s| (s.start, s.end)).chain(picks.iter().map(|p| (p.start, p.end))) {
        cuts.extend([a, b].into_iter().filter(|x| *x > from && *x < to));
    }
    cuts.sort_unstable();
    cuts.dedup();
    let mut out: Vec<Value> = vec![];
    let mut done = from;
    for w in cuts.windows(2) {
        let (a, b) = (w[0], w[1]);
        if a < done || a == b {
            continue;
        }
        let mut style = serde_json::Map::new();
        let mut link = None;
        for s in r.spans.iter().filter(|s| s.start <= a && b <= s.end) {
            match &s.style {
                Style::Bold => drop(style.insert("bold".into(), json!(true))),
                Style::Italic => drop(style.insert("italic".into(), json!(true))),
                Style::Strike => drop(style.insert("strike".into(), json!(true))),
                Style::Code => drop(style.insert("code".into(), json!(true))),
                Style::Link(u) => link = Some(u.clone()),
                _ => {}
            }
        }
        let code = style.contains_key("code");
        let mut e = match picks.iter().find(|p| p.start == a && !code && link.is_none()) {
            Some(p) => {
                done = p.end;
                p.element.clone()
            }
            None => match link {
                Some(u) => json!({ "type": "link", "url": u, "text": &r.text[a..b] }),
                None => json!({ "type": "text", "text": &r.text[a..b] }),
            },
        };
        if !style.is_empty() {
            e["style"] = Value::Object(style);
        }
        out.push(e);
    }
    out
}

/// The composer's text as Slack's client sends it: a `rich_text` block, and the same as
/// markup (what notifications and older clients show). `mentions`: (name, user ID) of the
/// "@Name" picked in the text; `here`: what ":name:" and "#name" can stand for.
pub fn to_blocks(text: &str, mentions: &[(String, String)], here: &Here) -> (Value, String) {
    let r = crate::richtext::markers_to_rich(text);
    let mut picks: Vec<Pick> = vec![];
    let free = |picks: &[Pick], a: usize, b: usize| picks.iter().all(|p| b <= p.start || a >= p.end);
    for (name, user) in mentions.iter().filter(|(n, u)| !n.is_empty() && !u.is_empty()) {
        for (i, m) in r.text.match_indices(&format!("@{name}")) {
            if free(&picks, i, i + m.len()) {
                picks.push(Pick { start: i, end: i + m.len(), element: json!({ "type": "user", "user_id": user }) });
            }
        }
    }
    for range in ["here", "channel", "everyone"] {
        for (i, m) in r.text.match_indices(&format!("@{range}")) {
            let word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | '@'));
            if !word(r.text[..i].chars().next_back()) && !r.text[i + m.len()..].chars().next().is_some_and(|c| c.is_alphanumeric() || matches!(c, '_' | '-')) && free(&picks, i, i + m.len()) {
                picks.push(Pick { start: i, end: i + m.len(), element: json!({ "type": "broadcast", "range": range }) });
            }
        }
    }
    for (a, b) in urls(&r.text) {
        if free(&picks, a, b) {
            picks.push(Pick { start: a, end: b, element: json!({ "type": "link", "url": &r.text[a..b] }) });
        }
    }
    for (i, _) in r.text.match_indices(':') {
        if let Some((end, name)) = emoji_at(&r.text, i)
            && free(&picks, i, end)
            && (here.emoji)(&name)
        {
            let mut element = json!({ "type": "emoji", "name": name });
            if let Some((base, tone)) = name.split_once("::skin-tone-") {
                element = json!({ "type": "emoji", "name": base, "skin_tone": tone.parse::<u8>().unwrap_or(0) });
            }
            picks.push(Pick { start: i, end, element });
        }
    }
    for (i, _) in r.text.match_indices('#') {
        if r.text[..i].chars().next_back().is_some_and(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '/' | '#' | '&')) {
            continue;
        }
        let rest = &r.text[i + 1..];
        let name = &rest[..rest.find(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '-'))).unwrap_or(rest.len())];
        let end = i + 1 + name.len();
        if !name.is_empty()
            && free(&picks, i, end)
            && let Some(id) = (here.channel)(name)
        {
            picks.push(Pick { start: i, end, element: json!({ "type": "channel", "channel_id": id }) });
        }
    }
    // In code and in a link's words, all is text.
    picks.retain(|p| !r.spans.iter().any(|s| matches!(s.style, Style::Code | Style::Pre(_) | Style::Link(_)) && s.start < p.end && p.start < s.end));
    // The blocks of the text (code, quotes, lists), in order, and what is between them.
    let mut tops: Vec<&Span> = r.spans.iter().filter(|s| matches!(s.style, Style::Pre(_) | Style::Quote | Style::List(_))).collect();
    tops.sort_by_key(|s| (s.start, std::cmp::Reverse(s.end)));
    let mut out: Vec<Value> = vec![];
    let mut at = 0;
    let between = |out: &mut Vec<Value>, mut a: usize, mut b: usize, first: bool, last: bool| {
        // The line breaks around a block are the block's own.
        if !first && r.text[a..b].starts_with('\n') {
            a += 1;
        }
        if !last && b > a && r.text[a..b].ends_with('\n') {
            b -= 1;
        }
        if a < b {
            out.push(json!({ "type": "rich_text_section", "elements": elements(&r, a, b, &picks) }));
        }
    };
    for s in tops {
        if s.start < at {
            continue;
        }
        between(&mut out, at, s.start, at == 0, false);
        match &s.style {
            Style::Pre(_) => out.push(json!({ "type": "rich_text_preformatted", "elements": [{ "type": "text", "text": &r.text[s.start..s.end] }], "border": 0 })),
            Style::Quote => out.push(json!({ "type": "rich_text_quote", "elements": elements(&r, s.start, s.end, &picks) })),
            Style::List(n) => {
                let mut items: Vec<&Span> = r.spans.iter().filter(|i| i.style == Style::Item && i.start >= s.start && i.end <= s.end).collect();
                items.sort_by_key(|i| i.start);
                let items: Vec<Value> = items.iter().map(|i| json!({ "type": "rich_text_section", "elements": elements(&r, i.start, i.end, &picks) })).collect();
                let mut l = json!({ "type": "rich_text_list", "style": if n.is_some() { "ordered" } else { "bullet" }, "indent": 0, "border": 0, "elements": items });
                if let Some(n) = n.filter(|n| *n > 1) {
                    l["offset"] = json!(n - 1);
                }
                out.push(l);
            }
            _ => {}
        }
        at = s.end.max(at);
    }
    between(&mut out, at, r.text.len(), at == 0, true);
    let block = json!([{ "type": "rich_text", "elements": out }]);
    let markup = to_mrkdwn(&block);
    (block, markup)
}

fn inline_mrkdwn(e: &Value) -> String {
    let s = |k: &str| e[k].as_str().unwrap_or_default();
    let mut t = match s("type") {
        "user" => format!("<@{}>", s("user_id")),
        "channel" => format!("<#{}>", s("channel_id")),
        "emoji" => match e["skin_tone"].as_u64() {
            Some(n) => format!(":{}::skin-tone-{n}:", s("name")),
            None => format!(":{}:", s("name")),
        },
        "broadcast" => format!("<!{}>", s("range")),
        "link" => match e["text"].as_str() {
            Some(l) => format!("<{}|{}>", escape(s("url")), escape(l).replace('|', "¦")),
            None => format!("<{}>", escape(s("url"))),
        },
        _ => escape(s("text")),
    };
    for (key, mark) in [("code", "`"), ("strike", "~"), ("italic", "_"), ("bold", "*")] {
        if e["style"][key].as_bool() == Some(true) && !t.trim().is_empty() {
            t = format!("{mark}{t}{mark}");
        }
    }
    t
}

/// The blocks of [to_blocks] as Slack's markup.
fn to_mrkdwn(blocks: &Value) -> String {
    let line = |e: &Value| e["elements"].as_array().into_iter().flatten().map(inline_mrkdwn).collect::<String>();
    let mut out: Vec<String> = vec![];
    for e in blocks[0]["elements"].as_array().into_iter().flatten() {
        match e["type"].as_str().unwrap_or_default() {
            "rich_text_preformatted" => out.push(format!("```{}```", line(e))),
            "rich_text_quote" => out.push(line(e).split('\n').map(|l| format!("&gt; {l}")).collect::<Vec<_>>().join("\n")),
            "rich_text_list" => {
                let first = e["offset"].as_u64().unwrap_or(0) + 1;
                for (i, item) in e["elements"].as_array().into_iter().flatten().enumerate() {
                    let mark = if e["style"].as_str() == Some("ordered") { format!("{}. ", first + i as u64) } else { "• ".to_string() };
                    out.push(format!("{mark}{}", line(item)));
                }
            }
            _ => out.push(line(e)),
        }
    }
    out.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names<R>(f: impl FnOnce(&Names) -> R) -> R {
        f(&Names {
            user: &|u| if u == "U1" { "Ana".into() } else { String::new() },
            channel: &|c| (c == "C1").then(|| "general".to_string()),
            group: &|g| (g == "S1").then(|| "design".to_string()),
            emoji: &|e| (e == "party").then(|| "https://emoji.slack-edge.com/T1/party/1.gif".to_string()),
            open: "https://acme.slack.com/archives/C1/p1",
        })
    }

    fn write(text: &str, mentions: &[(String, String)]) -> (Value, String) {
        to_blocks(text, mentions, &Here { emoji: &|e| e == "party" || emoji::emoji_of(e).is_some(), channel: &|c| (c == "general").then(|| "C1".to_string()) })
    }

    fn read(s: &str) -> (String, String) {
        names(|n| {
            let t = from_mrkdwn(s, n);
            (t.rich.to_plain(), t.rich.to_html())
        })
    }

    #[test]
    fn markup_is_read() {
        assert_eq!(read("*bold* _it_ ~no~ `x`").1, "<b>bold</b> <i>it</i> <s>no</s> <code>x</code>".to_string());
        assert_eq!(read("hi <@U1> in <#C1|old> &amp; <!subteam^S1> <!here>").0, "hi @Ana in #general & @design @here");
        assert_eq!(read("<@U9|bob>").0, "@bob");
        assert_eq!(read("*<@U1>*: done").1, "<b>@Ana</b>: done");
        let (plain, html) = read("see <https://a.example/x?a=1&amp;b=2|the page> or <https://b.example>");
        assert_eq!(plain, "see the page or https://b.example");
        assert!(html.contains("<a href=\"https://a.example/x?a=1&amp;b=2\">the page</a>"), "{html}");
        // Text on Slack, not markers.
        assert_eq!(read("a || b || c [x](https://y.example)").0, "a || b || c [x](https://y.example)");
        assert_eq!(read("&gt;quoted\nnot").1, "<blockquote>quoted</blockquote>not");
        assert_eq!(read("1 &lt; 2 &amp;&amp; 3 &gt; 2").0, "1 < 2 && 3 > 2");
    }

    #[test]
    fn only_safe_addresses_open() {
        assert_eq!(read("<javascript:alert(1)|click>").1, "click");
        assert!(read("<mailto:a@b.example|write>").1.contains("href=\"mailto:a@b.example\""));
        names(|n| {
            let t = from_blocks(&json!([{ "type": "actions", "elements": [{ "text": { "text": "Go" }, "url": "file:///etc/passwd" }] }]), n).unwrap();
            assert_eq!((t.rich.text.as_str(), t.rich.spans.len()), ("Go", 0));
        });
    }

    #[test]
    fn tables_and_videos_are_read() {
        let cell = json!({ "type": "rich_text", "elements": [{ "type": "rich_text_section", "elements": [{ "type": "text", "text": "Ana", "style": { "bold": true } }] }] });
        let b = json!([
            { "type": "table", "rows": [[{ "type": "raw_text", "text": "Name" }, { "type": "raw_text", "text": "Age" }], [cell, { "type": "raw_number", "value": 30 }]] },
            { "type": "video", "title": { "type": "plain_text", "text": "Demo" }, "title_url": "https://v.example/1", "description": { "type": "plain_text", "text": "How it works" } },
        ]);
        names(|n| {
            let t = from_blocks(&b, n).unwrap();
            assert_eq!(t.rich.text, "Name | Age\nAna | 30\nDemo\nHow it works");
            assert!(t.rich.to_html().contains("<b>Ana</b>"));
        });
    }

    #[test]
    fn people_of_shared_messages_are_named_not_called() {
        let m = json!({ "text": "see", "attachments": [{ "text": "ask <@U7>", "message_blocks": [{ "message": { "blocks": [{ "type": "rich_text", "elements": [{ "type": "rich_text_section", "elements": [{ "type": "user", "user_id": "U8" }] }] }] } }] }] });
        assert_eq!(people_shown(&m), ["U7", "U8"]);
        assert!(!calls(&m, "U7", &|_| false));
    }

    #[test]
    fn emoji_are_drawn_except_in_code() {
        assert_eq!(read("ok :+1: :wave::skin-tone-3: 10:30:15 `:+1:`").0, "ok 👍 👋🏼 10:30:15 :+1:");
        names(|n| {
            let t = from_mrkdwn("yes :party: :nope: *:party:*", n);
            assert_eq!(t.rich.text, "yes :party: :nope: :party:");
            assert_eq!(t.emojis, vec![(":party:".to_string(), "https://emoji.slack-edge.com/T1/party/1.gif".to_string())]);
        });
    }

    #[test]
    fn rich_text_blocks_are_read() {
        let b = json!([{ "type": "rich_text", "elements": [
            { "type": "rich_text_section", "elements": [
                { "type": "text", "text": "Hello " }, { "type": "user", "user_id": "U1", "style": { "bold": true } },
                { "type": "text", "text": " ok", "style": { "bold": true } }, { "type": "emoji", "name": "+1", "unicode": "1f44d" }, { "type": "text", "text": "\n" } ] },
            { "type": "rich_text_list", "style": "ordered", "elements": [
                { "type": "rich_text_section", "elements": [{ "type": "text", "text": "one" }] },
                { "type": "rich_text_section", "elements": [{ "type": "link", "url": "https://a.example", "text": "two" }] } ] },
            { "type": "rich_text_preformatted", "elements": [{ "type": "text", "text": "let x = 1;\nx" }] },
            { "type": "rich_text_quote", "elements": [{ "type": "text", "text": "said" }] } ] }]);
        names(|n| {
            let t = from_blocks(&b, n).unwrap();
            assert_eq!(t.rich.to_plain(), "Hello @Ana ok👍\n1. one\n2. two\nlet x = 1;\nx\n> said");
            assert_eq!(
                t.rich.to_html(),
                "Hello <b>@Ana ok</b>👍<ol><li>one</li><li><a href=\"https://a.example\">two</a></li></ol><pre><code>let x = 1;\nx</code></pre><blockquote>said</blockquote>"
            );
            assert!(from_blocks(&json!([{ "type": "divider" }]), n).is_none());
        });
    }

    #[test]
    fn cards_are_read() {
        let b = json!([
            { "type": "header", "text": { "type": "plain_text", "text": "Deploy :tada:" } },
            { "type": "section", "text": { "type": "mrkdwn", "text": "*main* by <@U1>" }, "fields": [{ "type": "mrkdwn", "text": "a" }] },
            { "type": "actions", "elements": [{ "type": "button", "text": { "type": "plain_text", "text": "Open" }, "url": "https://ci.example" }, { "type": "button", "text": { "text": "Stop" } }] },
            { "type": "context", "elements": [{ "type": "mrkdwn", "text": "now" }] } ]);
        names(|n| assert_eq!(from_blocks(&b, n).unwrap().rich.text, "Deploy 🎉\nmain by @Ana\na\nOpen · [Stop]\nnow"));
    }

    #[test]
    fn a_button_that_acts_opens_its_message_on_slack() {
        let b = json!([
            { "type": "section", "text": { "type": "mrkdwn", "text": "Approve?" }, "accessory": { "type": "static_select", "placeholder": { "type": "plain_text", "text": "Choose" } } },
            { "type": "section", "text": { "type": "mrkdwn", "text": "no button" }, "accessory": { "type": "image", "image_url": "https://a.example/i.png", "alt_text": "x" } },
            { "type": "actions", "elements": [{ "type": "button", "text": { "type": "plain_text", "text": "Yes :+1:" } }, { "type": "datepicker" }] } ]);
        names(|n| {
            let t = from_blocks(&b, n).unwrap();
            assert_eq!(t.rich.text, "Approve?\n[Choose]\nno button\n[Yes 👍]");
            assert_eq!(t.rich.to_html().matches("href=\"https://acme.slack.com/archives/C1/p1\"").count(), 2);
        });
    }

    #[test]
    fn emoji_and_channels_go_out_as_such() {
        let (b, m) = write("see #general, :party: :wave::skin-tone-3: #nowhere a#general 10:30:15 `:party: #general` https://a.example/#general", &[]);
        let l = b[0]["elements"][0]["elements"].as_array().unwrap();
        let of = |k: &str| l.iter().filter(|e| e["type"] == k).cloned().collect::<Vec<_>>();
        assert_eq!(of("channel"), [json!({ "type": "channel", "channel_id": "C1" })]);
        assert_eq!(of("emoji"), [json!({ "type": "emoji", "name": "party" }), json!({ "type": "emoji", "name": "wave", "skin_tone": 3 })]);
        assert_eq!(m, "see <#C1>, :party: :wave::skin-tone-3: #nowhere a#general 10:30:15 `:party: #general` <https://a.example/#general>");
    }

    #[test]
    fn a_topic_is_plain_text() {
        names(|n| assert_eq!(plain_topic("Q&amp;A with <@U1> in <#C1|x> 1 &lt; 2 <https://a.example|docs> :tada: a < b", n), "Q&A with @Ana in #general 1 < 2 docs 🎉 a < b"));
    }

    #[test]
    fn who_is_called() {
        let mine = |g: &str| g == "S1";
        assert!(calls(&json!({ "text": "hey <@U1>" }), "U1", &mine));
        assert!(!calls(&json!({ "text": "hey <@U2> U1" }), "U1", &mine));
        assert!(calls(&json!({ "text": "<!here> x" }), "U1", &mine));
        assert!(calls(&json!({ "text": "<!subteam^S1|@design>" }), "U1", &mine));
        assert!(!calls(&json!({ "text": "<!subteam^S2>" }), "U1", &mine));
        let b = |e: Value| json!({ "text": "", "blocks": [{ "type": "rich_text", "elements": [{ "type": "rich_text_section", "elements": [e] }] }] });
        assert!(calls(&b(json!({ "type": "user", "user_id": "U1" })), "U1", &mine));
        assert!(calls(&b(json!({ "type": "broadcast", "range": "channel" })), "U1", &mine));
        assert!(!calls(&b(json!({ "type": "text", "text": "x" })), "U1", &mine));
    }

    #[test]
    fn texts_go_out_as_rich_text() {
        let (b, m) = write("Hi @Ana Lee, *see* https://a.example/x. <ok>", &[("Ana Lee".into(), "U1".into())]);
        assert_eq!(
            b[0]["elements"][0]["elements"],
            json!([{ "type": "text", "text": "Hi " }, { "type": "user", "user_id": "U1" }, { "type": "text", "text": ", " },
                   { "type": "text", "text": "see", "style": { "bold": true } }, { "type": "text", "text": " " },
                   { "type": "link", "url": "https://a.example/x" }, { "type": "text", "text": ". <ok>" }])
        );
        assert_eq!(m, "Hi <@U1>, *see* <https://a.example/x>. &lt;ok&gt;");
        // Blocks take the line breaks around them.
        let (b, m) = write("a\n```x\ny```\n- one\n- two\n> q\nend", &[]);
        let kinds: Vec<&str> = b[0]["elements"].as_array().unwrap().iter().map(|e| e["type"].as_str().unwrap()).collect();
        assert_eq!(kinds, ["rich_text_section", "rich_text_preformatted", "rich_text_list", "rich_text_quote", "rich_text_section"]);
        assert_eq!(m, "a\n```x\ny```\n• one\n• two\n&gt; q\nend");
        let (b, _) = write("@here mail me@here.example `@here`", &[]);
        assert_eq!(b[0]["elements"][0]["elements"][0], json!({ "type": "broadcast", "range": "here" }));
        assert_eq!(b[0]["elements"][0]["elements"].as_array().unwrap().len(), 3);
        // What goes out reads back the same.
        names(|n| assert_eq!(from_blocks(&write("*a* and _b_\n1. x\n2. y", &[]).0, n).unwrap().rich.to_plain(), "a and b\n1. x\n2. y"));
    }
}
