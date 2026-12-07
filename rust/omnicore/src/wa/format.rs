//! WhatsApp's text formatting (*bold*, _italic_, ~strike~, `code`, ```block```, "> " quotes,
//! "- " and "1. " lists) in the app's rich-text form: the body without the marks, and the
//! same text as limited HTML in "formatted_body" ("org.matrix.custom.html").

use serde_json::{Value, json};

/// Sets "format" and "formatted_body" on a text content and strips the marks from its body,
/// when the text has any formatting (otherwise it is left as it is).
pub(super) fn apply(content: &mut Value) {
    let Some(text) = content["body"].as_str() else { return };
    if let Some((plain, html)) = convert(text) {
        content["body"] = json!(plain);
        content["format"] = json!("org.matrix.custom.html");
        content["formatted_body"] = json!(html);
    }
}

/// (plain text, HTML) of a WhatsApp text, or None when it has no formatting at all.
pub(super) fn convert(text: &str) -> Option<(String, String)> {
    if !text.contains(['*', '_', '~', '`', '>', '-', '.']) {
        return None;
    }
    let mut plain = String::new();
    let mut html = String::new();
    let mut formatted = false;
    // Code blocks first: nothing inside them is formatting.
    let mut rest = text;
    let mut parts: Vec<(bool, &str)> = vec![];
    while let Some(start) = rest.find("```") {
        let Some(len) = rest[start + 3..].find("```") else { break };
        if len == 0 {
            break;
        }
        parts.push((false, &rest[..start]));
        parts.push((true, &rest[start + 3..start + 3 + len]));
        rest = &rest[start + 3 + len + 3..];
    }
    parts.push((false, rest));
    for (code, part) in parts {
        if code {
            formatted = true;
            plain.push_str(part);
            if part.contains('\n') {
                html.push_str(&format!("<pre><code>{}</code></pre>", escape(part)));
            } else {
                html.push_str(&format!("<code>{}</code>", escape(part)));
            }
        } else {
            let (p, h, f) = blocks(part);
            formatted |= f;
            plain.push_str(&p);
            html.push_str(&h);
        }
    }
    formatted.then_some((plain, html))
}

#[derive(PartialEq, Clone, Copy)]
enum Block {
    Para,
    Quote,
    Bullets,
    Numbers,
}

/// Lines grouped into quotes and lists; the rest is text with line breaks.
fn blocks(text: &str) -> (String, String, bool) {
    let (mut plain, mut html, mut formatted) = (String::new(), String::new(), false);
    let mut open = Block::Para;
    let lines: Vec<&str> = text.split('\n').collect();
    for (n, line) in lines.iter().enumerate() {
        let (kind, inner) = if let Some(q) = line.strip_prefix("> ") {
            (Block::Quote, q)
        } else if let Some(b) = line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")) {
            (Block::Bullets, b)
        } else if let Some(i) = numbered(line) {
            (Block::Numbers, i)
        } else {
            (Block::Para, *line)
        };
        if kind != open {
            html.push_str(close(open));
            html.push_str(match kind {
                Block::Quote => "<blockquote>",
                Block::Bullets => "<ul>",
                Block::Numbers => "<ol>",
                Block::Para => "",
            });
            if kind != Block::Para {
                formatted = true;
            }
        } else if n > 0 && kind == Block::Quote {
            html.push_str("<br>");
        }
        let (p, h, f) = inline(inner);
        formatted |= f;
        // The plain text keeps the list's marks (they read as a list), not the quote's.
        match kind {
            Block::Bullets => plain.push_str("• "),
            Block::Numbers => plain.push_str(&line[..line.len() - inner.len()]),
            _ => {}
        }
        plain.push_str(&p);
        match kind {
            Block::Bullets | Block::Numbers => html.push_str(&format!("<li>{h}</li>")),
            _ => html.push_str(&h),
        }
        if n + 1 < lines.len() {
            plain.push('\n');
            if kind == Block::Para {
                html.push_str("<br>");
            }
        }
        open = kind;
    }
    html.push_str(close(open));
    (plain, html, formatted)
}

fn close(b: Block) -> &'static str {
    match b {
        Block::Quote => "</blockquote>",
        Block::Bullets => "</ul>",
        Block::Numbers => "</ol>",
        Block::Para => "",
    }
}

/// "12. text" → "text".
fn numbered(line: &str) -> Option<&str> {
    let digits = line.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits == 0 || digits > 3 {
        return None;
    }
    line[digits..].strip_prefix(". ")
}

/// Bold, italic, strike and inline code within a line; links as links.
fn inline(s: &str) -> (String, String, bool) {
    let chars: Vec<char> = s.chars().collect();
    let (mut plain, mut html, mut formatted) = (String::new(), String::new(), false);
    let mut i = 0;
    let mut text_from = 0;
    let flush = |from: usize, to: usize, plain: &mut String, html: &mut String| {
        let t: String = chars[from..to].iter().collect();
        plain.push_str(&t);
        html.push_str(&links(&t));
    };
    while i < chars.len() {
        let c = chars[i];
        if let Some(tag) = tag_of(c)
            && opens(&chars, i)
            && let Some(end) = closing(&chars, i)
        {
            flush(text_from, i, &mut plain, &mut html);
            let inner: String = chars[i + 1..end].iter().collect();
            if c == '`' {
                plain.push_str(&inner);
                html.push_str(&format!("<code>{}</code>", escape(&inner)));
            } else {
                let (p, h, _) = inline(&inner);
                plain.push_str(&p);
                html.push_str(&format!("<{tag}>{h}</{tag}>"));
            }
            formatted = true;
            i = end + 1;
            text_from = i;
            continue;
        }
        i += 1;
    }
    flush(text_from, chars.len(), &mut plain, &mut html);
    (plain, html, formatted)
}

fn tag_of(c: char) -> Option<&'static str> {
    match c {
        '*' => Some("b"),
        '_' => Some("i"),
        '~' => Some("s"),
        '`' => Some("code"),
        _ => None,
    }
}

/// A mark opens at the start or after a space or punctuation, before a non-space.
fn opens(chars: &[char], i: usize) -> bool {
    let before_ok = i == 0 || !chars[i - 1].is_alphanumeric();
    let after_ok = chars.get(i + 1).is_some_and(|c| !c.is_whitespace() && *c != chars[i]);
    before_ok && after_ok
}

/// Where the same mark closes: after a non-space, before the end, a space or punctuation.
/// Looked for within 2000 characters: a long text full of marks never closed would otherwise
/// take each mark's whole rest of the text.
fn closing(chars: &[char], i: usize) -> Option<usize> {
    let mark = chars[i];
    (i + 2..chars.len().min(i + 2000)).find(|&j| chars[j] == mark && !chars[j - 1].is_whitespace() && chars.get(j + 1).is_none_or(|c| !c.is_alphanumeric()))
}

pub(super) fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// Escaped text with its web addresses as links.
fn links(s: &str) -> String {
    let mut out = String::new();
    for (n, word) in s.split(' ').enumerate() {
        if n > 0 {
            out.push(' ');
        }
        let trimmed = word.trim_end_matches(['.', ',', ';', ':', '!', '?', ')']);
        if (trimmed.starts_with("https://") || trimmed.starts_with("http://")) && trimmed.len() > 8 {
            let e = escape(trimmed);
            out.push_str(&format!("<a href=\"{e}\">{e}</a>{}", escape(&word[trimmed.len()..])));
        } else {
            out.push_str(&escape(word));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_text_is_left_alone() {
        assert_eq!(convert("salut, ça va ?"), None);
        assert_eq!(convert("2*3 = 6 and a_b_c"), None);
        assert_eq!(convert("price: 5 - 3"), None);
    }

    #[test]
    fn marks_become_tags() {
        let (p, h) = convert("a *bold* and _it_ ~gone~ `x<y`").unwrap();
        assert_eq!(p, "a bold and it gone x<y");
        assert_eq!(h, "a <b>bold</b> and <i>it</i> <s>gone</s> <code>x&lt;y</code>");
        let (p, h) = convert("*bold _both_*").unwrap();
        assert_eq!(p, "bold both");
        assert_eq!(h, "<b>bold <i>both</i></b>");
        // Not a mark inside a word or around spaces.
        assert_eq!(convert("snake_case_name and * not *"), None);
    }

    #[test]
    fn blocks_quotes_lists() {
        let (p, h) = convert("```let x = 1;\nx```").unwrap();
        assert_eq!(p, "let x = 1;\nx");
        assert_eq!(h, "<pre><code>let x = 1;\nx</code></pre>");
        let (p, h) = convert("> quoted\n> again\nafter").unwrap();
        assert_eq!(p, "quoted\nagain\nafter");
        assert_eq!(h, "<blockquote>quoted<br>again</blockquote>after");
        let (p, h) = convert("list:\n- one\n- *two*\n1. first").unwrap();
        assert_eq!(p, "list:\n• one\n• two\n1. first");
        assert_eq!(h, "list:<br><ul><li>one</li><li><b>two</b></li></ul><ol><li>first</li></ol>");
    }

    #[test]
    fn links_and_escaping() {
        let (_, h) = convert("*see* https://example.org/a?b=1&c=2.").unwrap();
        assert_eq!(h, "<b>see</b> <a href=\"https://example.org/a?b=1&amp;c=2\">https://example.org/a?b=1&amp;c=2</a>.");
        let mut c = json!({ "msgtype": "m.text", "body": "_hi_ <3" });
        apply(&mut c);
        assert_eq!(c["body"], "hi <3");
        assert_eq!(c["formatted_body"], "<i>hi</i> &lt;3");
        assert_eq!(c["format"], "org.matrix.custom.html");
    }
}
