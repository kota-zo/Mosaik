//! Rich text shared by every network: what a message's formatting is, read from one form and
//! written in another.
//!
//! - Markers, as typed in the app's composer and as WhatsApp writes them: `*bold*`,
//!   `_italic_`, `~strike~`, `` `code` ``, ```` ```block``` ````, `||spoiler||`.
//! - Spans over a plain text ([Rich]), the form the others go through (and the one a
//!   network with entities, such as Telegram, works from: [Rich::utf16_spans]).
//! - HTML as Matrix carries it in `formatted_body` (`org.matrix.custom.html`), limited to
//!   b, i, s, u, code, pre, a href, blockquote, span data-mx-spoiler, br, ul/ol/li.
//! - Discord's markdown: read from received messages ([discord_to_rich]) and written for
//!   sent ones ([markers_to_discord]).
//!
//! Offsets are byte offsets into [Rich::text]. Spans nest: one never starts inside another
//! and ends outside it.

// Markers to spans, spans to UTF-16 entities and markers to content fields are for the
// networks whose own senders and readers take them up (Telegram entities, WhatsApp).
#![allow(dead_code)]

use serde_json::{json, Value};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Style {
    Bold,
    Italic,
    Underline,
    Strike,
    Code,
    /// A code block, with its language when one was given.
    Pre(Option<String>),
    Spoiler,
    Link(String),
    Quote,
    /// A list; `Some(n)` numbered from n.
    List(Option<u32>),
    Item,
}

impl Style {
    fn block(&self) -> bool {
        matches!(self, Style::Pre(_) | Style::Quote | Style::List(_) | Style::Item)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span {
    pub start: usize,
    pub end: usize,
    pub style: Style,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Rich {
    pub text: String,
    pub spans: Vec<Span>,
}

impl Rich {
    pub fn plain(text: &str) -> Rich {
        Rich { text: text.to_string(), spans: vec![] }
    }

    pub fn is_plain(&self) -> bool {
        self.spans.is_empty()
    }

    /// Opens a span at the end of the text; [Rich::close] sets where it ends. Opening before
    /// the content is added keeps outer spans before inner ones.
    fn open(&mut self, style: Style) -> usize {
        self.spans.push(Span { start: self.text.len(), end: self.text.len(), style });
        self.spans.len() - 1
    }

    fn close(&mut self, i: usize) {
        self.spans[i].end = self.text.len();
    }

    /// Spans sorted outer first, empty inline ones dropped.
    fn ordered(&self) -> Vec<Span> {
        let mut s: Vec<Span> = self.spans.iter().filter(|s| s.end > s.start || s.style.block()).cloned().collect();
        s.sort_by(|a, b| a.start.cmp(&b.start).then(b.end.cmp(&a.end)));
        s
    }

    /// The text without its formatting, as a message's `body`: quotes keep their "> " and
    /// list items their bullet or number, so a notification still reads right.
    pub fn to_plain(&self) -> String {
        let spans = self.ordered();
        let mut prefixes: Vec<(usize, String)> = vec![];
        for s in &spans {
            match &s.style {
                Style::Quote => {
                    prefixes.push((s.start, "> ".into()));
                    for (i, _) in self.text[s.start..s.end].match_indices('\n') {
                        prefixes.push((s.start + i + 1, "> ".into()));
                    }
                }
                Style::Item => prefixes.push((s.start, item_mark(&spans, s))),
                _ => {}
            }
        }
        prefixes.sort_by_key(|p| p.0);
        let mut out = String::with_capacity(self.text.len() + prefixes.len() * 3);
        let mut at = 0;
        for (pos, p) in prefixes {
            out.push_str(&self.text[at..pos]);
            out.push_str(&p);
            at = pos;
        }
        out.push_str(&self.text[at..]);
        out
    }

    /// The text as `formatted_body` HTML.
    pub fn to_html(&self) -> String {
        let spans = self.ordered();
        let mut out = String::with_capacity(self.text.len() * 2);
        let mut stack: Vec<&Span> = vec![];
        let mut next = 0;
        let mut pre = 0;
        // Set right after a block ends or starts: the line break it stands for isn't written.
        let mut swallow = false;
        let bytes: Vec<(usize, char)> = self.text.char_indices().collect();
        let mut k = 0;
        loop {
            let pos = bytes.get(k).map(|b| b.0).unwrap_or(self.text.len());
            while let Some(top) = stack.last() {
                if top.end > pos {
                    break;
                }
                let top = stack.pop().unwrap();
                close_tag(&mut out, &top.style);
                if matches!(top.style, Style::Pre(_)) {
                    pre -= 1;
                }
                if top.style.block() {
                    swallow = true;
                }
            }
            while next < spans.len() && spans[next].start == pos {
                let s = &spans[next];
                next += 1;
                open_tag(&mut out, &s.style);
                if matches!(s.style, Style::Pre(_)) {
                    pre += 1;
                }
                if s.style.block() {
                    swallow = false;
                }
                if s.end == pos {
                    close_tag(&mut out, &s.style);
                    if matches!(s.style, Style::Pre(_)) {
                        pre -= 1;
                    }
                } else {
                    stack.push(s);
                }
            }
            let Some(&(_, c)) = bytes.get(k) else { break };
            k += 1;
            if c == '\n' {
                // A break before a block opens is the block's own.
                let before_block = spans[next..].iter().take_while(|s| s.start == pos + 1).any(|s| s.style.block());
                if pre > 0 {
                    out.push('\n');
                } else if !(swallow || before_block) {
                    out.push_str("<br>");
                }
                swallow = false;
                continue;
            }
            swallow = false;
            escape_into(&mut out, c);
        }
        while let Some(top) = stack.pop() {
            close_tag(&mut out, &top.style);
        }
        out
    }

    /// The content fields for this text: `body`, and the HTML when there is formatting.
    pub fn content_fields(&self, content: &mut Value) {
        content["body"] = json!(self.to_plain());
        if !self.is_plain() {
            content["format"] = json!("org.matrix.custom.html");
            content["formatted_body"] = json!(self.to_html());
        }
    }

    /// The inline spans with UTF-16 offsets and lengths, as Telegram's entities count them.
    pub fn utf16_spans(&self) -> Vec<(usize, usize, Style)> {
        let u16_at = |byte: usize| self.text[..byte].encode_utf16().count();
        self.ordered().into_iter().map(|s| (u16_at(s.start), u16_at(s.end) - u16_at(s.start), s.style)).collect()
    }
}

fn open_tag(out: &mut String, s: &Style) {
    match s {
        Style::Bold => out.push_str("<b>"),
        Style::Italic => out.push_str("<i>"),
        Style::Underline => out.push_str("<u>"),
        Style::Strike => out.push_str("<s>"),
        Style::Code => out.push_str("<code>"),
        Style::Pre(None) => out.push_str("<pre><code>"),
        Style::Pre(Some(lang)) => {
            out.push_str("<pre><code class=\"language-");
            for c in lang.chars() {
                escape_into(out, c);
            }
            out.push_str("\">");
        }
        Style::Spoiler => out.push_str("<span data-mx-spoiler>"),
        Style::Link(url) => {
            out.push_str("<a href=\"");
            for c in url.chars() {
                escape_into(out, c);
            }
            out.push_str("\">");
        }
        Style::Quote => out.push_str("<blockquote>"),
        Style::List(None) => out.push_str("<ul>"),
        Style::List(Some(1)) => out.push_str("<ol>"),
        Style::List(Some(n)) => out.push_str(&format!("<ol start=\"{n}\">")),
        Style::Item => out.push_str("<li>"),
    }
}

fn close_tag(out: &mut String, s: &Style) {
    out.push_str(match s {
        Style::Bold => "</b>",
        Style::Italic => "</i>",
        Style::Underline => "</u>",
        Style::Strike => "</s>",
        Style::Code => "</code>",
        Style::Pre(_) => "</code></pre>",
        Style::Spoiler => "</span>",
        Style::Link(_) => "</a>",
        Style::Quote => "</blockquote>",
        Style::List(None) => "</ul>",
        Style::List(Some(_)) => "</ol>",
        Style::Item => "</li>",
    })
}

fn escape_into(out: &mut String, c: char) {
    match c {
        '&' => out.push_str("&amp;"),
        '<' => out.push_str("&lt;"),
        '>' => out.push_str("&gt;"),
        '"' => out.push_str("&quot;"),
        c => out.push(c),
    }
}

/// Escapes text for HTML.
pub fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        escape_into(&mut out, c);
    }
    out
}

// ---- Markers (the composer's and WhatsApp's) ----

fn is_word(c: char) -> bool {
    c.is_alphanumeric()
}

/// A text with markers as spans. Lines starting "> " are quotes.
pub fn markers_to_rich(text: &str) -> Rich {
    let mut r = Rich::default();
    with_code_blocks(text, &mut r, marker_lines);
    r
}

/// Reads `text`'s code blocks (which can span lines) as such, and what is between them
/// with `between`.
fn with_code_blocks(text: &str, r: &mut Rich, between: fn(&str, &mut Rich)) {
    let mut rest = text;
    while let Some(open) = rest.find("```") {
        let Some(close) = rest[open + 3..].find("```") else { break };
        let inner = &rest[open + 3..open + 3 + close];
        if inner.trim().is_empty() {
            break;
        }
        between(&rest[..open], r);
        let inner = inner.strip_prefix('\n').unwrap_or(inner);
        let inner = inner.strip_suffix('\n').unwrap_or(inner);
        let p = r.open(Style::Pre(None));
        r.text.push_str(inner);
        r.close(p);
        rest = &rest[open + 3 + close + 3..];
    }
    between(rest, r);
}

/// Lines with inline markers; those starting "> " are quotes, "- ", "* " or "1. " list items.
fn marker_lines(text: &str, r: &mut Rich) {
    let lines: Vec<&str> = text.split('\n').collect();
    let quoted = |l: &str| l.starts_with("> ") || l == ">";
    let mut i = 0;
    while i < lines.len() {
        if i > 0 {
            r.text.push('\n');
        }
        if let Some((first, _)) = marker_item(lines[i]) {
            // A list: the items that follow, numbered or not as the first one is.
            let l = r.open(Style::List(first));
            let start = i;
            while i < lines.len() && marker_item(lines[i]).is_some_and(|(n, _)| n.is_some() == first.is_some()) {
                if i > start {
                    r.text.push('\n');
                }
                let (_, item) = marker_item(lines[i]).unwrap_or((None, ""));
                let it = r.open(Style::Item);
                inline_markers(item, r);
                r.close(it);
                i += 1;
            }
            r.close(l);
            continue;
        }
        if quoted(lines[i]) {
            let q = r.open(Style::Quote);
            let first = i;
            while i < lines.len() && quoted(lines[i]) {
                if i > first {
                    r.text.push('\n');
                }
                inline_markers(lines[i].get(2..).unwrap_or(""), r);
                i += 1;
            }
            r.close(q);
            continue;
        }
        inline_markers(lines[i], r);
        i += 1;
    }
}

/// Lines with inline markers only.
fn marker_inline_lines(text: &str, r: &mut Rich) {
    for (n, line) in text.split('\n').enumerate() {
        if n > 0 {
            r.text.push('\n');
        }
        inline_markers(line, r);
    }
}

/// Inline markers, appended to `r`.
fn inline_markers(s: &str, r: &mut Rich) {
    let cs: Vec<(usize, char)> = s.char_indices().collect();
    let at = |k: usize| cs.get(k).map(|x| x.1);
    let byte = |k: usize| cs.get(k).map(|x| x.0).unwrap_or(s.len());
    let mut k = 0;
    while k < cs.len() {
        let c = cs[k].1;
        let prev = if k == 0 { None } else { at(k - 1) };
        let rest = &s[byte(k)..];
        if rest.starts_with("```") {
            if let Some(end) = rest[3..].find("```") {
                let inner = &rest[3..3 + end];
                if !inner.trim().is_empty() {
                    let inner = inner.strip_prefix('\n').unwrap_or(inner);
                    let inner = inner.strip_suffix('\n').unwrap_or(inner);
                    let p = r.open(Style::Pre(None));
                    r.text.push_str(inner);
                    r.close(p);
                    let to = byte(k) + 3 + end + 3;
                    while k < cs.len() && byte(k) < to {
                        k += 1;
                    }
                    continue;
                }
            }
        }
        if c == '`' {
            if let Some(end) = rest[1..].find(['`', '\n']).filter(|e| rest[1 + e..].starts_with('`')) {
                if end > 0 {
                    let p = r.open(Style::Code);
                    r.text.push_str(&rest[1..1 + end]);
                    r.close(p);
                    let to = byte(k) + 1 + end + 1;
                    while k < cs.len() && byte(k) < to {
                        k += 1;
                    }
                    continue;
                }
            }
        }
        // A link written as [label](https://…): the label shows, the address is the link's.
        if c == '['
            && let Some((label, url, len)) = marker_link(rest)
        {
            let p = r.open(Style::Link(url.to_string()));
            inline_markers(label, r);
            r.close(p);
            let to = byte(k) + len;
            while k < cs.len() && byte(k) < to {
                k += 1;
            }
            continue;
        }
        if rest.starts_with("||") {
            if let Some(end) = rest[2..].find("||") {
                if end > 0 && !rest[2..2 + end].contains('\n') {
                    let p = r.open(Style::Spoiler);
                    inline_markers(&rest[2..2 + end], r);
                    r.close(p);
                    let to = byte(k) + 2 + end + 2;
                    while k < cs.len() && byte(k) < to {
                        k += 1;
                    }
                    continue;
                }
            }
        }
        if matches!(c, '*' | '_' | '~') && !prev.is_some_and(|p| is_word(p) || p == c) {
            let style = match c {
                '*' => Style::Bold,
                '_' => Style::Italic,
                _ => Style::Strike,
            };
            // A run of two or more ("**") is text: not a marker of this kind.
            let next = at(k + 1);
            if next.is_some_and(|n| !n.is_whitespace() && n != c) {
                let mut e = k + 2;
                let mut found = None;
                while e < cs.len() {
                    let ec = cs[e].1;
                    if ec == '\n' {
                        break;
                    }
                    if ec == c && !cs[e - 1].1.is_whitespace() && !at(e + 1).is_some_and(|n| is_word(n) || n == c) {
                        found = Some(e);
                        break;
                    }
                    e += 1;
                }
                if let Some(e) = found {
                    let p = r.open(style);
                    inline_markers(&s[byte(k + 1)..byte(e)], r);
                    r.close(p);
                    k = e + 1;
                    continue;
                }
            }
        }
        r.text.push(c);
        k += 1;
    }
}

/// `[label](https://address)` at the start of `s`: the label, the address and the length
/// of the whole. Only web addresses, on one line, the label not empty.
fn marker_link(s: &str) -> Option<(&str, &str, usize)> {
    let close = s.find("](")?;
    let label = &s[1..close];
    if label.trim().is_empty() || label.contains(['\n', '[', ']']) {
        return None;
    }
    let after = &s[close + 2..];
    let end = after.find(')')?;
    let url = &after[..end];
    let lower = url.to_ascii_lowercase();
    if !(lower.starts_with("https://") || lower.starts_with("http://")) || url.len() <= 8 || url.contains([' ', '\n', '(']) {
        return None;
    }
    Some((label, url, close + 2 + end + 1))
}

/// Text written with `[label](address)` links, for a network with no hidden links: each
/// one as "label (address)", or the address alone when the label is the address.
pub fn links_as_text(text: &str) -> String {
    if !text.contains("](") {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find('[') {
        out.push_str(&rest[..i]);
        match marker_link(&rest[i..]) {
            Some((label, url, len)) => {
                if label.trim() == url {
                    out.push_str(url);
                } else {
                    out.push_str(label);
                    out.push_str(" (");
                    out.push_str(url);
                    out.push(')');
                }
                rest = &rest[i + len..];
            }
            None => {
                out.push('[');
                rest = &rest[i + 1..];
            }
        }
    }
    out.push_str(rest);
    out
}

impl Rich {
    /// The text as a network takes it with its spans, offsets in UTF-16 units: list items
    /// with their "- " or "1. " (no network formats lists), quotes with "> " when the network
    /// has no quotes of its own (`quotes` false), links as "label (address)" when it has no
    /// hidden links (`links` false). The spans given are those the network formats.
    pub fn wire(&self, quotes: bool, links: bool) -> (String, Vec<(usize, usize, Style)>) {
        let spans = self.ordered();
        // (byte of the text, prefix?, what goes in): prefixes start what follows, suffixes end
        // what came before.
        let mut inserts: Vec<(usize, bool, String)> = vec![];
        for s in &spans {
            match &s.style {
                Style::Item => inserts.push((s.start, true, item_mark(&spans, s))),
                Style::Quote if !quotes => {
                    inserts.push((s.start, true, "> ".into()));
                    for (i, _) in self.text[s.start..s.end].match_indices('\n') {
                        inserts.push((s.start + i + 1, true, "> ".into()));
                    }
                }
                Style::Link(url) if !links && self.text[s.start..s.end].trim() != url => {
                    inserts.push((s.end, false, format!(" ({url})")));
                }
                _ => {}
            }
        }
        // At one place: suffixes first, then prefixes (outer ones first, as `ordered` gives them).
        inserts.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
        let n = self.text.len();
        let (mut before, mut after) = (vec![0usize; n + 1], vec![0usize; n + 1]);
        let mut out = String::with_capacity(n + inserts.iter().map(|x| x.2.len()).sum::<usize>());
        let mut ins = inserts.into_iter().peekable();
        let mut at = 0;
        for pos in 0..=n {
            if !self.text.is_char_boundary(pos) {
                continue;
            }
            out.push_str(&self.text[at..pos]);
            at = pos;
            before[pos] = out.len();
            while let Some((p, _, t)) = ins.peek() {
                if *p != pos {
                    break;
                }
                out.push_str(t);
                ins.next();
            }
            after[pos] = out.len();
        }
        let u16_at = |byte: usize| out[..byte].encode_utf16().count();
        let kept = spans
            .into_iter()
            .filter(|s| match &s.style {
                Style::List(_) | Style::Item => false,
                Style::Quote => quotes,
                Style::Link(_) => links,
                _ => true,
            })
            .map(|s| {
                let (a, b) = (after[s.start], before[s.end].max(after[s.start]));
                let (a, b) = (u16_at(a), u16_at(b));
                (a, b - a, s.style)
            })
            .filter(|(_, len, _)| *len > 0)
            .collect();
        (out, kept)
    }
}

/// An item's "- " or its number ("3. "), from its list.
fn item_mark(spans: &[Span], s: &Span) -> String {
    let list = spans.iter().filter(|l| matches!(l.style, Style::List(_)) && l.start <= s.start && l.end >= s.end).last();
    match list.map(|l| &l.style) {
        Some(Style::List(Some(first))) => {
            let n = spans.iter().filter(|o| o.style == Style::Item && list.is_some_and(|l| o.start >= l.start && o.end <= l.end) && o.start < s.start).count();
            format!("{}. ", *first as usize + n)
        }
        _ => "- ".into(),
    }
}

/// A text with markers as a message's content fields (`body`, and the HTML when there is
/// formatting).
pub fn markers_content(text: &str, content: &mut Value) {
    markers_to_rich(text).content_fields(content);
}

/// The composer's markers in Discord's markdown: bold doubles its stars, strike its tildes;
/// italic, code, code blocks, spoilers and quotes are written the same.
pub fn markers_to_discord(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 8);
    // Lines are kept as they are (quotes, lists); only inline markers change.
    let mut r = Rich::default();
    with_code_blocks(text, &mut r, marker_inline_lines);
    let spans = r.ordered();
    let mut stack: Vec<&Span> = vec![];
    let mut next = 0;
    fn mark(s: &Style) -> &'static str {
        match s {
            Style::Bold => "**",
            Style::Italic => "_",
            Style::Strike => "~~",
            Style::Code => "`",
            Style::Pre(_) => "```",
            Style::Spoiler => "||",
            Style::Underline => "__",
            _ => "",
        }
    }
    fn link_open(out: &mut String, s: &Style) {
        if matches!(s, Style::Link(_)) {
            out.push('[');
        }
    }
    fn link_close(out: &mut String, s: &Style) {
        if let Style::Link(url) = s {
            out.push_str("](");
            out.push_str(url);
            out.push(')');
        }
    }
    // A code block's fence stands on its own line: Discord reads a word right after the
    // opening fence as the block's language.
    fn open_mark(out: &mut String, s: &Style) {
        link_open(out, s);
        out.push_str(mark(s));
        if matches!(s, Style::Pre(_)) {
            out.push('\n');
        }
    }
    fn close_mark(out: &mut String, s: &Style) {
        if matches!(s, Style::Pre(_)) {
            out.push('\n');
        }
        out.push_str(mark(s));
        link_close(out, s);
    }
    fn emit<'a>(pos: usize, out: &mut String, spans: &'a [Span], next: &mut usize, stack: &mut Vec<&'a Span>) {
        while let Some(top) = stack.last() {
            if top.end > pos {
                break;
            }
            close_mark(out, &stack.pop().unwrap().style);
        }
        while *next < spans.len() && spans[*next].start == pos {
            open_mark(out, &spans[*next].style);
            if spans[*next].end == pos {
                close_mark(out, &spans[*next].style);
            } else {
                stack.push(&spans[*next]);
            }
            *next += 1;
        }
    }
    for (pos, c) in r.text.char_indices() {
        emit(pos, &mut out, &spans, &mut next, &mut stack);
        out.push(c);
    }
    emit(r.text.len(), &mut out, &spans, &mut next, &mut stack);
    while let Some(top) = stack.pop() {
        close_mark(&mut out, &top.style);
    }
    out
}

// ---- Discord's markdown ----

const DISCORD_ESCAPABLE: &str = "\\*_~`|>#-[]()<:@!.";

/// A received Discord message's markdown as spans: bold, italic, underline, strike, code,
/// code blocks, spoilers, masked links, quotes (`>` and `>>>`), headings (bold) and lists.
pub fn discord_to_rich(text: &str) -> Rich {
    let mut r = Rich::default();
    let lines: Vec<&str> = text.split('\n').collect();
    let mut i = 0;
    let mut first = true;
    let nl = |r: &mut Rich, first: &mut bool| {
        if !*first {
            r.text.push('\n');
        }
        *first = false;
    };
    while i < lines.len() {
        let line = lines[i];
        // A code block reads raw lines up to its end.
        if let Some(open) = line.find("```").filter(|o| !line[..*o].ends_with('\\')) {
            let joined = lines[i..].join("\n");
            if let Some(close) = joined[open + 3..].find("```") {
                nl(&mut r, &mut first);
                discord_inline(&joined[..open], &mut r);
                let mut inner = &joined[open + 3..open + 3 + close];
                let mut lang = None;
                if let Some(eol) = inner.find('\n') {
                    let head = &inner[..eol];
                    if !head.is_empty() && head.chars().all(|c| c.is_ascii_alphanumeric() || "+-#._".contains(c)) {
                        lang = Some(head.to_string());
                        inner = &inner[eol + 1..];
                    } else if head.is_empty() {
                        inner = &inner[1..];
                    }
                }
                let inner = inner.strip_suffix('\n').unwrap_or(inner);
                let p = r.open(Style::Pre(lang));
                r.text.push_str(inner);
                r.close(p);
                let end = open + 3 + close + 3;
                let consumed_lines = joined[..end].matches('\n').count();
                let tail_end = joined[end..].find('\n').map(|n| end + n).unwrap_or(joined.len());
                discord_inline(&joined[end..tail_end], &mut r);
                i += consumed_lines + 1;
                continue;
            }
        }
        if let Some(rest) = line.strip_prefix(">>> ") {
            // The rest of the message is quoted.
            nl(&mut r, &mut first);
            let q = r.open(Style::Quote);
            let all = std::iter::once(rest).chain(lines[i + 1..].iter().copied()).collect::<Vec<_>>().join("\n");
            let inner = discord_to_rich(&all);
            append(&mut r, inner);
            r.close(q);
            break;
        }
        if line.starts_with("> ") || line == ">" {
            nl(&mut r, &mut first);
            let q = r.open(Style::Quote);
            let mut block = vec![];
            while i < lines.len() && (lines[i].starts_with("> ") || lines[i] == ">") {
                block.push(lines[i].get(2..).unwrap_or(""));
                i += 1;
            }
            let inner = discord_to_rich(&block.join("\n"));
            append(&mut r, inner);
            r.close(q);
            continue;
        }
        if let Some((ordered, _)) = list_item(line) {
            nl(&mut r, &mut first);
            let l = r.open(Style::List(ordered));
            let mut n = 0;
            while i < lines.len() {
                let Some((o, item)) = list_item(lines[i]) else { break };
                if o.is_some() != ordered.is_some() {
                    break;
                }
                if n > 0 {
                    r.text.push('\n');
                }
                let it = r.open(Style::Item);
                discord_inline(item, &mut r);
                r.close(it);
                n += 1;
                i += 1;
            }
            r.close(l);
            continue;
        }
        nl(&mut r, &mut first);
        let heading = ["### ", "## ", "# "].iter().find_map(|h| line.strip_prefix(h));
        if let Some(h) = heading {
            let b = r.open(Style::Bold);
            discord_inline(h, &mut r);
            r.close(b);
        } else if let Some(sub) = line.strip_prefix("-# ") {
            discord_inline(sub, &mut r);
        } else {
            discord_inline(line, &mut r);
        }
        i += 1;
    }
    r
}

/// A list item as typed in the composer: "- x" or "3. x" at the start of the line ("* x"
/// stays text: a star there is more often the start of bold).
fn marker_item(line: &str) -> Option<(Option<u32>, &str)> {
    if line.starts_with(' ') || line.starts_with("* ") {
        return None;
    }
    list_item(line).filter(|(_, item)| !item.trim().is_empty())
}

/// "- x", "* x" or "3. x" (after up to a few spaces): whether numbered (from which number) and the item.
fn list_item(line: &str) -> Option<(Option<u32>, &str)> {
    let l = line.trim_start_matches(' ');
    if line.len() - l.len() > 3 {
        return None;
    }
    if let Some(x) = l.strip_prefix("- ").or_else(|| l.strip_prefix("* ")) {
        return Some((None, x));
    }
    let digits = l.bytes().take_while(u8::is_ascii_digit).count();
    if (1..=9).contains(&digits) && l[digits..].starts_with(". ") {
        return Some((l[..digits].parse().ok(), &l[digits + 2..]));
    }
    None
}

/// Appends `other` (with its spans moved) to `r`.
fn append(r: &mut Rich, other: Rich) {
    let base = r.text.len();
    r.text.push_str(&other.text);
    r.spans.extend(other.spans.into_iter().map(|s| Span { start: s.start + base, end: s.end + base, style: s.style }));
}

/// Finds where a delimiter closes in `s` (from byte `from`): not escaped, not followed by
/// the same character (so "***x***" closes on its last pair), the content not empty.
fn find_close(s: &str, from: usize, delim: &str) -> Option<usize> {
    let d0 = delim.chars().next()?;
    let mut k = from;
    while k < s.len() {
        let rest = &s[k..];
        if rest.starts_with('\\') {
            k += 1 + rest[1..].chars().next().map(char::len_utf8).unwrap_or(0);
            continue;
        }
        if rest.starts_with('`') {
            // Code inside: its content isn't read for delimiters.
            if let Some(e) = rest[1..].find('`') {
                k += e + 2;
                continue;
            }
        }
        if rest.starts_with(delim) && k > from && !rest[delim.len()..].starts_with(d0) {
            return Some(k);
        }
        k += rest.chars().next().map(char::len_utf8).unwrap_or(1);
    }
    None
}

/// Discord's inline markdown, appended to `r`.
fn discord_inline(s: &str, r: &mut Rich) {
    let mut k = 0;
    while k < s.len() {
        let rest = &s[k..];
        let c = rest.chars().next().unwrap();
        let prev = s[..k].chars().next_back();
        if c == '\\' {
            if let Some(n) = rest[1..].chars().next().filter(|n| DISCORD_ESCAPABLE.contains(*n)) {
                r.text.push(n);
                k += 1 + n.len_utf8();
                continue;
            }
        }
        if c == '`' {
            let ticks = if rest.starts_with("``") { 2 } else { 1 };
            let delim = &rest[..ticks];
            if let Some(e) = rest[ticks..].find(delim) {
                let inner = rest[ticks..ticks + e].trim_matches(' ');
                if !inner.is_empty() {
                    let p = r.open(Style::Code);
                    r.text.push_str(inner);
                    r.close(p);
                    k += ticks + e + ticks;
                    continue;
                }
            }
        }
        if c == '[' {
            // A masked link: [label](https://…)
            if let Some(close) = rest.find("](") {
                let label = &rest[1..close];
                let after = &rest[close + 2..];
                if let Some(end) = after.find(')') {
                    let url = after[..end].trim().trim_start_matches('<').trim_end_matches('>');
                    if !label.is_empty() && !label.contains('\n') && (url.starts_with("https://") || url.starts_with("http://")) && !url.contains(' ') {
                        let p = r.open(Style::Link(url.to_string()));
                        discord_inline(label, r);
                        r.close(p);
                        k += close + 2 + end + 1;
                        continue;
                    }
                }
            }
        }
        if c == '<' && (rest.starts_with("<https://") || rest.starts_with("<http://")) {
            // A link written so it shows no preview: the address.
            if let Some(end) = rest.find('>').filter(|e| !rest[..*e].contains(' ')) {
                r.text.push_str(&rest[1..end]);
                k += end + 1;
                continue;
            }
        }
        let pairs: [(&str, Style); 5] = [("**", Style::Bold), ("__", Style::Underline), ("~~", Style::Strike), ("||", Style::Spoiler), ("*", Style::Italic)];
        let mut matched = false;
        for (delim, style) in pairs {
            if !rest.starts_with(delim) {
                continue;
            }
            let start = k + delim.len();
            if delim == "*" && s[start..].starts_with(char::is_whitespace) {
                continue;
            }
            if let Some(end) = find_close(s, start, delim) {
                if delim == "*" && s[..end].ends_with(char::is_whitespace) {
                    continue;
                }
                let p = r.open(style);
                discord_inline(&s[start..end], r);
                r.close(p);
                k = end + delim.len();
                matched = true;
                break;
            }
        }
        if matched {
            continue;
        }
        if c == '_' && !prev.is_some_and(|p| p.is_alphanumeric() || p == '_') {
            // _italic_ needs word edges: snake_case stays as it is.
            let start = k + 1;
            let mut e = start;
            let mut found = None;
            while e < s.len() {
                let ch = s[e..].chars().next().unwrap();
                if ch == '\\' {
                    e += 1 + s[e + 1..].chars().next().map(char::len_utf8).unwrap_or(0);
                    continue;
                }
                if ch == '_' && e > start && !s[e + 1..].starts_with(|n: char| n.is_alphanumeric() || n == '_') {
                    found = Some(e);
                    break;
                }
                e += ch.len_utf8();
            }
            if let Some(e) = found {
                let p = r.open(Style::Italic);
                discord_inline(&s[start..e], r);
                r.close(p);
                k = e + 1;
                continue;
            }
        }
        r.text.push(c);
        k += c.len_utf8();
    }
}

/// A received Discord text as content fields: the body without markdown, and the HTML
/// when there was formatting.
pub fn discord_content(text: &str, content: &mut Value) {
    discord_to_rich(text).content_fields(content);
}

/// [discord_content] for a text whose mentions and emoji were already written out ("@name",
/// ":name:"): those are kept as they are, never read as markdown ("@_x_" stays).
pub fn discord_content_keeping(text: &str, keep: &[String], content: &mut Value) {
    let mut keep: Vec<&String> = keep.iter().filter(|k| !k.is_empty()).collect();
    keep.sort_by(|a, b| b.len().cmp(&a.len()).then(a.cmp(b)));
    keep.dedup();
    let token = |i: usize| format!("\u{E000}{i}\u{E001}");
    let mut t = text.to_string();
    for (i, k) in keep.iter().enumerate() {
        t = t.replace(k.as_str(), &token(i));
    }
    discord_content(&t, content);
    for (key, html) in [("body", false), ("formatted_body", true)] {
        let Some(mut s) = content[key].as_str().map(String::from) else { continue };
        for (i, k) in keep.iter().enumerate() {
            s = s.replace(&token(i), &if html { escape(k) } else { k.to_string() });
        }
        content[key] = json!(s);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn html(t: &str) -> String {
        markers_to_rich(t).to_html()
    }

    #[test]
    fn markers_lists_and_links() {
        let r = markers_to_rich("Courses:\n- *pain*\n- lait\n1. un\n2. deux\nvoir [le site](https://example.org/a?b=1)");
        assert_eq!(
            r.to_html(),
            "Courses:<ul><li><b>pain</b></li><li>lait</li></ul><ol><li>un</li><li>deux</li></ol>voir <a href=\"https://example.org/a?b=1\">le site</a>"
        );
        assert_eq!(r.to_plain(), "Courses:\n- pain\n- lait\n1. un\n2. deux\nvoir le site");
        // Not a link: no web address, a space in it, or no label.
        for t in ["[a](ftp://x.y)", "[a](https://x y)", "[](https://x.y)", "[a] (https://x.y)"] {
            assert!(markers_to_rich(t).spans.is_empty(), "{t}");
        }
        assert_eq!(links_as_text("see [docs](https://x.y/d) or [https://a.b](https://a.b), [x]"), "see docs (https://x.y/d) or https://a.b, [x]");
    }

    #[test]
    fn wire_forms_for_each_network() {
        let r = markers_to_rich("> *hi*\n- a [b](https://x.y)\n😀 _c_");
        // Telegram: quotes and links its own, items keep their dash.
        let (t, spans) = r.wire(true, true);
        assert_eq!(t, "hi\n- a b\n😀 c");
        assert_eq!(
            spans,
            vec![(0, 2, Style::Quote), (0, 2, Style::Bold), (7, 1, Style::Link("https://x.y".into())), (12, 1, Style::Italic)]
        );
        // Signal: neither: "> " and "label (address)" in the text, the bold moved past "> ".
        let (t, spans) = r.wire(false, false);
        assert_eq!(t, "> hi\n- a b (https://x.y)\n😀 c");
        assert_eq!(spans, vec![(2, 2, Style::Bold), (28, 1, Style::Italic)]);
        // Numbered items keep their numbers, from the first one.
        let (t, _) = markers_to_rich("3. x\n4. *y*").wire(true, true);
        assert_eq!(t, "3. x\n4. y");
        // "* " at a line's start stays text (bold more often than a list).
        assert_eq!(markers_to_rich("* not a list").to_plain(), "* not a list");
    }

    #[test]
    fn discord_keeps_links() {
        assert_eq!(markers_to_discord("*b* [site](https://x.y)"), "**b** [site](https://x.y)");
    }

    #[test]
    fn markers_inline() {
        assert_eq!(html("a *bold* b"), "a <b>bold</b> b");
        assert_eq!(html("_it_ ~gone~ `x*y*`"), "<i>it</i> <s>gone</s> <code>x*y*</code>");
        assert_eq!(html("*bold _and it_*"), "<b>bold <i>and it</i></b>");
        assert_eq!(html("||secret||"), "<span data-mx-spoiler>secret</span>");
        assert_eq!(html("2*3*4 = x"), "2*3*4 = x");
        assert_eq!(html("snake_case_name"), "snake_case_name");
        assert_eq!(html("* not bold *"), "* not bold *");
        assert_eq!(html("**literal**"), "**literal**");
        assert_eq!(html("<a & \"b\">"), "&lt;a &amp; &quot;b&quot;&gt;");
        let r = markers_to_rich("hi *there*");
        assert_eq!(r.to_plain(), "hi there");
        assert!(markers_to_rich("plain text").is_plain());
    }

    #[test]
    fn markers_blocks() {
        assert_eq!(html("a\n```\nfn x() {\n  *y*\n}\n```\nb"), "a<pre><code>fn x() {\n  *y*\n}</code></pre>b");
        assert_eq!(html("> quoted *b*\n> two\nafter"), "<blockquote>quoted <b>b</b><br>two</blockquote>after");
        let r = markers_to_rich("> q\nx");
        assert_eq!(r.to_plain(), "> q\nx");
        assert_eq!(html("line1\nline2"), "line1<br>line2");
    }

    #[test]
    fn markers_content_fields() {
        let mut c = json!({ "msgtype": "m.text" });
        markers_content("*hey*", &mut c);
        assert_eq!(c["body"], "hey");
        assert_eq!(c["format"], "org.matrix.custom.html");
        assert_eq!(c["formatted_body"], "<b>hey</b>");
        let mut c = json!({});
        markers_content("hey", &mut c);
        assert_eq!(c["body"], "hey");
        assert!(c.get("formatted_body").is_none());
    }

    #[test]
    fn utf16_offsets() {
        let r = markers_to_rich("😀 *b*");
        assert_eq!(r.utf16_spans(), vec![(3, 1, Style::Bold)]);
    }

    #[test]
    fn to_discord() {
        assert_eq!(markers_to_discord("*b* _i_ ~s~ `c` ||sp||"), "**b** _i_ ~~s~~ `c` ||sp||");
        assert_eq!(markers_to_discord("*bold ~both~*"), "**bold ~~both~~**");
        assert_eq!(markers_to_discord("```\n*x*\n```"), "```\n*x*\n```");
        assert_eq!(markers_to_discord("see ```py\nx = 1```"), "see ```\npy\nx = 1\n```");
        assert_eq!(markers_to_discord("```one```"), "```\none\n```");
        assert_eq!(markers_to_discord("no change here: 2*3"), "no change here: 2*3");
        assert_eq!(markers_to_discord("> *q*\nb"), "> **q**\nb");
    }

    fn dc(t: &str) -> String {
        discord_to_rich(t).to_html()
    }

    #[test]
    fn discord_inline_markdown() {
        assert_eq!(dc("**b** *i* _i2_ __u__ ~~s~~ ||sp||"), "<b>b</b> <i>i</i> <i>i2</i> <u>u</u> <s>s</s> <span data-mx-spoiler>sp</span>");
        assert_eq!(dc("***both***"), "<b><i>both</i></b>");
        assert_eq!(dc("__*ui*__"), "<u><i>ui</i></u>");
        assert_eq!(dc("snake_case_word"), "snake_case_word");
        assert_eq!(dc("\\*not\\* italic"), "*not* italic");
        assert_eq!(dc("`**raw**` and ``a ` b``"), "<code>**raw**</code> and <code>a ` b</code>");
        assert_eq!(dc("[site](https://example.com/a?b=1&c) end"), "<a href=\"https://example.com/a?b=1&amp;c\">site</a> end");
        assert_eq!(dc("see <https://example.com>"), "see https://example.com");
        assert_eq!(dc("2 * 3 * 4"), "2 * 3 * 4");
        assert_eq!(dc("a < b & c"), "a &lt; b &amp; c");
    }

    #[test]
    fn discord_blocks() {
        assert_eq!(dc("```rust\nlet x = 1;\n```"), "<pre><code class=\"language-rust\">let x = 1;</code></pre>");
        assert_eq!(dc("a\n```\n**x**\n```\nb"), "a<pre><code>**x**</code></pre>b");
        assert_eq!(dc("> one\n> **two**\nout"), "<blockquote>one<br><b>two</b></blockquote>out");
        assert_eq!(dc("x\n>>> all\nof it"), "x<blockquote>all<br>of it</blockquote>");
        assert_eq!(dc("# Title\ntext"), "<b>Title</b><br>text");
        assert_eq!(dc("-# small"), "small");
        assert_eq!(dc("- a\n- *b*\nend"), "<ul><li>a</li><li><i>b</i></li></ul>end");
        assert_eq!(dc("3. c\n4. d"), "<ol start=\"3\"><li>c</li><li>d</li></ol>");
    }

    #[test]
    fn discord_mentions_kept() {
        let mut c = json!({});
        discord_content_keeping("hi @_cool_ **and** :a_b_c: <x>", &["@_cool_".into(), ":a_b_c:".into()], &mut c);
        assert_eq!(c["body"], "hi @_cool_ and :a_b_c: <x>");
        assert_eq!(c["formatted_body"], "hi @_cool_ <b>and</b> :a_b_c: &lt;x&gt;");
        let mut c = json!({});
        discord_content_keeping("@_cool_", &["@_cool_".into()], &mut c);
        assert_eq!(c["body"], "@_cool_");
        assert!(c.get("formatted_body").is_none());
    }

    #[test]
    fn discord_plain_body() {
        let r = discord_to_rich("**hi** there\n> quote\n- item\n1. first\n2. second");
        assert_eq!(r.to_plain(), "hi there\n> quote\n- item\n1. first\n2. second");
        let mut c = json!({});
        discord_content("just text", &mut c);
        assert_eq!(c["body"], "just text");
        assert!(c.get("format").is_none());
    }
}
