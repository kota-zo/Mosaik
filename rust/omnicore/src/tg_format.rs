//! Telegram's formatting, both ways: a message's entities (bold, links, spoilers…, placed by
//! UTF-16 offsets) as the app's HTML (`formatted_body`), and the markers the app writes
//! (`*bold*`, `_italic_`, `~strike~`, `` `code` ``, ```` ```pre``` ````, `||spoiler||`) as entities.
//!
//! Only plain data here (no grammers types): tg.rs maps Telegram's entities to `Ent` and back.

/// The kinds of formatting the app shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    Bold,
    Italic,
    Underline,
    Strike,
    Code,
    Pre,
    Spoiler,
    Blockquote,
    /// A link with its own address (Telegram's text URL).
    Link(String),
}

/// One formatted span, in UTF-16 code units (as Telegram counts them).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ent {
    pub kind: Kind,
    pub offset: usize,
    pub length: usize,
}

fn escape(out: &mut String, c: char) {
    match c {
        '&' => out.push_str("&amp;"),
        '<' => out.push_str("&lt;"),
        '>' => out.push_str("&gt;"),
        '"' => out.push_str("&quot;"),
        c => out.push(c),
    }
}

fn open_tag(k: &Kind) -> String {
    match k {
        Kind::Bold => "<b>".into(),
        Kind::Italic => "<i>".into(),
        Kind::Underline => "<u>".into(),
        Kind::Strike => "<s>".into(),
        Kind::Code => "<code>".into(),
        Kind::Pre => "<pre><code>".into(),
        Kind::Spoiler => "<span data-mx-spoiler>".into(),
        Kind::Blockquote => "<blockquote>".into(),
        Kind::Link(url) => {
            let mut s = String::from("<a href=\"");
            url.chars().for_each(|c| escape(&mut s, c));
            s.push_str("\">");
            s
        }
    }
}

fn close_tag(k: &Kind) -> &'static str {
    match k {
        Kind::Bold => "</b>",
        Kind::Italic => "</i>",
        Kind::Underline => "</u>",
        Kind::Strike => "</s>",
        Kind::Code => "</code>",
        Kind::Pre => "</code></pre>",
        Kind::Spoiler => "</span>",
        Kind::Blockquote => "</blockquote>",
        Kind::Link(_) => "</a>",
    }
}

/// The most entities of a message shown as formatting (Telegram's apps send far fewer).
pub const MAX_ENTITIES: usize = 256;

/// The text with its entities as HTML; None when nothing in it is formatted. Overlapping spans
/// (Telegram allows bold across part of a link…) are closed and opened again around each other.
pub fn to_html(text: &str, ents: &[Ent]) -> Option<String> {
    let total: usize = text.encode_utf16().count();
    // At most MAX_ENTITIES spans: overlapping ones are closed and opened again at each end,
    // so a message with thousands would only cost time on the receiving loop.
    let mut ents: Vec<&Ent> = ents.iter().filter(|e| e.length > 0 && e.offset < total).take(MAX_ENTITIES).collect();
    if ents.is_empty() {
        return None;
    }
    // Outer spans first: by start, then the longest.
    ents.sort_by(|a, b| a.offset.cmp(&b.offset).then(b.length.cmp(&a.length)));
    let end = |e: &Ent| (e.offset + e.length).min(total);
    let mut out = String::with_capacity(text.len() + 32);
    let mut open: Vec<&Ent> = vec![];
    let mut next = 0;
    let mut pos = 0usize;
    let mut chars = text.chars().peekable();
    loop {
        // Spans ending here close; the ones opened inside them close first and open again.
        if open.iter().any(|e| end(e) <= pos) {
            let mut reopen = vec![];
            while let Some(e) = open.pop() {
                out.push_str(close_tag(&e.kind));
                if end(e) > pos {
                    reopen.push(e);
                }
                if !open.iter().any(|e| end(e) <= pos) {
                    break;
                }
            }
            for e in reopen.into_iter().rev() {
                out.push_str(&open_tag(&e.kind));
                open.push(e);
            }
        }
        while next < ents.len() && ents[next].offset <= pos {
            let e = ents[next];
            next += 1;
            if end(e) > pos {
                out.push_str(&open_tag(&e.kind));
                open.push(e);
            }
        }
        let Some(c) = chars.next() else { break };
        let in_pre = open.iter().any(|e| matches!(e.kind, Kind::Pre | Kind::Code));
        if c == '\n' && !in_pre {
            out.push_str("<br>");
        } else {
            escape(&mut out, c);
        }
        pos += c.len_utf16();
    }
    while let Some(e) = open.pop() {
        out.push_str(close_tag(&e.kind));
    }
    Some(out)
}

/// The text as sent (markers taken out) and its entities. A text without markers comes back as
/// it is, with no entities.
pub fn from_markers(text: &str) -> (String, Vec<Ent>) {
    if !text.contains(['*', '_', '~', '`', '|', '>', '[', '-', '.']) {
        return (text.to_string(), vec![]);
    }
    // The app's markers (richtext.rs): quotes become Telegram's blockquotes, [label](address)
    // its text links; list items keep their "- " or number (Telegram has no lists).
    let (out, spans) = crate::richtext::markers_to_rich(text).wire(true, true);
    use crate::richtext::Style;
    let ents = spans
        .into_iter()
        .filter_map(|(offset, length, style)| {
            let kind = match style {
                Style::Bold => Kind::Bold,
                Style::Italic => Kind::Italic,
                Style::Underline => Kind::Underline,
                Style::Strike => Kind::Strike,
                Style::Code => Kind::Code,
                Style::Pre(_) => Kind::Pre,
                Style::Spoiler => Kind::Spoiler,
                Style::Quote => Kind::Blockquote,
                Style::Link(u) => Kind::Link(u),
                Style::List(_) | Style::Item => return None,
            };
            Some(Ent { kind, offset, length })
        })
        .collect();
    (out, ents)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(kind: Kind, offset: usize, length: usize) -> Ent {
        Ent { kind, offset, length }
    }

    #[test]
    fn plain_text_has_no_html() {
        assert_eq!(to_html("hello", &[]), None);
    }

    /// Thousands of staggered spans: only the first MAX_ENTITIES count, the HTML stays small.
    #[test]
    fn many_overlapping_entities_are_capped() {
        let text = "x".repeat(20_000);
        let ents: Vec<Ent> = (0..10_000).map(|i| e(Kind::Bold, i, 10_000)).collect();
        let html = to_html(&text, &ents).unwrap();
        assert!(html.len() < 2_000_000, "{} bytes", html.len());
        assert_eq!(html.matches("<b>").count(), html.matches("</b>").count());
    }

    #[test]
    fn spans_and_escaping() {
        let html = to_html("a <b> & c", &[e(Kind::Bold, 2, 3)]).unwrap();
        assert_eq!(html, "a <b>&lt;b&gt;</b> &amp; c");
        let html = to_html("see here", &[e(Kind::Link("https://x.y/?a=1&b=\"2\"".into()), 4, 4)]).unwrap();
        assert_eq!(html, "see <a href=\"https://x.y/?a=1&amp;b=&quot;2&quot;\">here</a>");
    }

    #[test]
    fn offsets_count_utf16_units() {
        // "😀" is two UTF-16 units: the bold word starts at 3, not 2.
        let html = to_html("😀 hi there", &[e(Kind::Bold, 3, 2)]).unwrap();
        assert_eq!(html, "😀 <b>hi</b> there");
    }

    #[test]
    fn nested_and_overlapping() {
        let html = to_html("bold italic", &[e(Kind::Bold, 0, 11), e(Kind::Italic, 5, 6)]).unwrap();
        assert_eq!(html, "<b>bold <i>italic</i></b>");
        // Bold 0..6 and italic 3..9 overlap: italic closes and opens again around bold's end.
        let html = to_html("abcdefghi", &[e(Kind::Bold, 0, 6), e(Kind::Italic, 3, 6)]).unwrap();
        assert_eq!(html, "<b>abc<i>def</i></b><i>ghi</i>");
    }

    #[test]
    fn line_breaks_and_spoilers() {
        let html = to_html("a\nb", &[e(Kind::Spoiler, 2, 1)]).unwrap();
        assert_eq!(html, "a<br><span data-mx-spoiler>b</span>");
        let html = to_html("x\ny", &[e(Kind::Pre, 0, 3)]).unwrap();
        assert_eq!(html, "<pre><code>x\ny</code></pre>");
    }

    #[test]
    fn markers_become_entities() {
        let (t, ents) = from_markers("hi *bold* and _it_ ~no~");
        assert_eq!(t, "hi bold and it no");
        assert_eq!(ents, vec![e(Kind::Bold, 3, 4), e(Kind::Italic, 12, 2), e(Kind::Strike, 15, 2)]);
        let (t, ents) = from_markers("a `x*y*` b");
        assert_eq!(t, "a x*y* b");
        assert_eq!(ents, vec![e(Kind::Code, 2, 4)]);
        // A code block's fences on their own lines: the lines they stand on are not its text.
        let (t, ents) = from_markers("```\nfn main() {}\n```");
        assert_eq!(t, "fn main() {}");
        assert_eq!(ents, vec![e(Kind::Pre, 0, 12)]);
        let (t, ents) = from_markers("||secret *b*||");
        assert_eq!(t, "secret b");
        assert_eq!(ents, vec![e(Kind::Spoiler, 0, 8), e(Kind::Bold, 7, 1)]);
    }

    #[test]
    fn markers_left_alone_inside_words() {
        let (t, ents) = from_markers("snake_case_name and 2*3*4");
        assert_eq!(t, "snake_case_name and 2*3*4");
        assert!(ents.is_empty());
        let (t, ents) = from_markers("* not bold *");
        assert_eq!(t, "* not bold *");
        assert!(ents.is_empty());
        let (t, ents) = from_markers("a || b");
        assert_eq!(t, "a || b");
        assert!(ents.is_empty());
    }

    #[test]
    fn marker_offsets_after_emoji() {
        let (t, ents) = from_markers("😀 *ok*");
        assert_eq!(t, "😀 ok");
        assert_eq!(ents, vec![e(Kind::Bold, 3, 2)]);
        assert_eq!("😀".encode_utf16().count(), 2);
    }

    #[test]
    fn round_trip() {
        let (t, ents) = from_markers("*a* _b_");
        assert_eq!(to_html(&t, &ents).unwrap(), "<b>a</b> <i>b</i>");
    }
}
