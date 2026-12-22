//! LinkedIn's formatted text (AttributedText: bold, italic, underline, links, lists,
//! paragraphs, line breaks, mentions) as the app's shared rich text (crate::richtext).

use std::cmp::Reverse;
use std::collections::{BTreeSet, BinaryHeap};

use serde_json::Value;

use super::{types::Text, urn};
use crate::richtext::{Rich, Span, Style};

/// A received text: its formatting, and the people it names (name as written without its "@",
/// profile ID). Offsets are code points; a span out of the text is dropped, one that runs past
/// its end is cut.
pub fn read(t: &Text) -> (Rich, Vec<(String, String)>) {
    let mut chars: Vec<char> = t.text.chars().collect();
    let n = chars.len();
    // Paragraphs, lists and items are lines of their own: a break where one starts or ends.
    let (mut starts, mut ends, mut breaks) = (BTreeSet::new(), BTreeSet::new(), BTreeSet::new());
    let mut blocks: Vec<(usize, usize, Style)> = vec![];
    let mut inline: Vec<(usize, usize, Style)> = vec![];
    let mut people = vec![];
    for a in &t.attributes {
        let Some(s) = usize::try_from(a.start).ok().filter(|s| *s < n) else { continue };
        let Some(len) = usize::try_from(a.length).ok().filter(|l| *l > 0) else { continue };
        let e = s.saturating_add(len).min(n);
        let kind = |k: &str| a.attribute_kind.get(k).filter(|v| !v.is_null());
        if kind("bold").is_some() {
            inline.push((s, e, Style::Bold));
        } else if let Some(u) = kind("entity") {
            let who = u["urn"].as_str().filter(|u| matches!(urn::kind(u), Some("fsd_profile" | "fs_miniProfile"))).map(urn::profile_id);
            if chars[s] == '@' && let Some(id) = who.filter(|i| !i.is_empty()) {
                let name: String = chars[s + 1..e].iter().collect();
                if !name.trim().is_empty() {
                    people.push((name.trim().to_string(), id));
                }
            }
        } else if let Some(h) = kind("hyperlink") {
            let url = h["url"].as_str().unwrap_or_default().trim();
            let lower = url.to_ascii_lowercase();
            let shown: String = chars[s..e].iter().collect();
            // An address shown as it is is a link already.
            if ["https://", "http://", "mailto:"].iter().any(|p| lower.starts_with(p)) && shown.trim() != url {
                inline.push((s, e, Style::Link(url.to_string())));
            }
        } else if kind("italic").is_some() {
            inline.push((s, e, Style::Italic));
        } else if kind("underline").is_some() {
            inline.push((s, e, Style::Underline));
        } else if kind("lineBreak").is_some() {
            if chars[s].is_whitespace() {
                chars[s] = '\n';
            } else {
                breaks.insert(s);
            }
        } else if let Some(style) = kind("list")
            .map(|l: &Value| Style::List((l["ordered"] == true).then_some(1)))
            .or_else(|| kind("listItem").map(|_| Style::Item))
        {
            starts.insert(s);
            ends.insert(e);
            // Its own line break, when it has one, is not part of it.
            let end = (s + 1..=e).rev().find(|e| chars[e - 1] != '\n').unwrap_or(s + 1);
            blocks.push((s, end, style));
        } else if kind("paragraph").is_some() {
            starts.insert(s);
            ends.insert(e);
        }
        // Subscript, superscript: shown as they are.
    }

    let mut rich = Rich::default();
    // Where each character starts, and where what comes before it ends (before the break).
    let (mut start_at, mut end_at) = (vec![0; n + 1], vec![0; n + 1]);
    for i in 0..=n {
        end_at[i] = rich.text.len();
        let edge = breaks.contains(&i) || starts.contains(&i) || (ends.contains(&i) && chars.get(i) != Some(&'\n'));
        if i > 0 && i < n && chars[i - 1] != '\n' && edge {
            rich.text.push('\n');
        }
        start_at[i] = rich.text.len();
        if let Some(c) = chars.get(i) {
            rich.text.push(*c);
        }
    }

    // Lists before their items, each inside the one before it.
    blocks.sort_by_key(|(s, e, st)| (*s, Reverse(*e), *st == Style::Item));
    let mut open: Vec<usize> = vec![];
    let mut cuts = BTreeSet::new();
    for (s, e, style) in blocks {
        while open.last().is_some_and(|end| *end <= s) {
            open.pop();
        }
        // Crossing another one, or an item of no list: not readable as a list.
        if open.last().is_some_and(|end| e > *end) || (style == Style::Item && open.is_empty()) {
            continue;
        }
        open.push(e);
        cuts.extend([s, e]);
        rich.spans.push(Span { start: start_at[s], end: end_at[e], style });
    }

    // Inline formatting, cut where blocks or other spans end so that all of it nests.
    let mut todo: BinaryHeap<Reverse<(usize, Reverse<usize>, usize)>> = BinaryHeap::new();
    for (i, (s, e, _)) in inline.iter().enumerate() {
        let mut from = *s;
        for cut in cuts.range(s + 1..*e).copied().chain([*e]) {
            todo.push(Reverse((from, Reverse(cut), i)));
            from = cut;
        }
    }
    let mut open: Vec<usize> = vec![];
    while let Some(Reverse((s, Reverse(mut e), i))) = todo.pop() {
        while open.last().is_some_and(|end| *end <= s) {
            open.pop();
        }
        if let Some(end) = open.last().copied().filter(|end| e > *end) {
            todo.push(Reverse((end, Reverse(e), i)));
            e = end;
        }
        open.push(e);
        rich.spans.push(Span { start: start_at[s], end: end_at[e], style: inline[i].2.clone() });
    }
    (rich, people)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// `(start, length, kind, its value)` as LinkedIn gives them: every other kind null.
    fn text(t: &str, attributes: &[(i64, i64, &str, Value)]) -> Text {
        let list: Vec<Value> = attributes
            .iter()
            .map(|(s, l, k, v)| {
                let mut kind = json!({ "hyperlink": null, "listItem": null, "paragraph": null, "lineBreak": null, "bold": null, "list": null, "italic": null, "entity": null });
                kind[*k] = v.clone();
                json!({ "start": s, "length": l, "attributeKind": kind })
            })
            .collect();
        serde_json::from_value(json!({ "text": t, "attributes": list })).unwrap()
    }

    fn html(t: &str, attributes: &[(i64, i64, &str, Value)]) -> String {
        read(&text(t, attributes)).0.to_html()
    }

    #[test]
    fn inline_formatting_counts_in_code_points() {
        let x = json!({});
        assert_eq!(html("🚀 é bold it", &[(4, 4, "bold", x.clone()), (9, 2, "italic", x.clone())]), "🚀 é <b>bold</b> <i>it</i>");
        assert_eq!(html("see here", &[(4, 4, "hyperlink", json!({ "url": "https://a.b/c?d=1&e" }))]), "see <a href=\"https://a.b/c?d=1&amp;e\">here</a>");
        // Not an address to open, or one that shows already.
        assert_eq!(html("x", &[(0, 1, "hyperlink", json!({ "url": "javascript:alert(1)" }))]), "x");
        assert!(read(&text("https://a.b", &[(0, 11, "hyperlink", json!({ "url": "https://a.b" }))])).0.is_plain());
        // Out of the text: dropped; past its end: cut; crossing: nested.
        assert_eq!(html("ab", &[(5, 1, "bold", x.clone()), (-1, 2, "bold", x.clone()), (1, 9, "bold", x.clone())]), "a<b>b</b>");
        assert_eq!(html("abcdef", &[(0, 4, "bold", x.clone()), (2, 4, "italic", x.clone())]), "<b>ab<i>cd</i></b><i>ef</i>");
    }

    /// The start of mautrix-linkedin's captured example (attributedtext/example1.json): its
    /// paragraphs follow each other with no line break in the text.
    #[test]
    fn paragraphs_are_lines() {
        let x = json!({});
        let t = "Hi Test!\nChasing leads that aren't converting?There’s a smarter way!";
        let (r, _) = read(&text(t, &[(0, 8, "paragraph", x.clone()), (8, 1, "lineBreak", x.clone()), (8, 1, "paragraph", x.clone()), (9, 37, "paragraph", x.clone()), (46, 22, "paragraph", x.clone())]));
        assert_eq!(r.text, "Hi Test!\n\nChasing leads that aren't converting?\nThere’s a smarter way!");
        assert!(r.is_plain());
        // Already on lines of their own: nothing added.
        assert_eq!(read(&text("a\nb", &[(0, 1, "paragraph", x.clone()), (2, 1, "paragraph", x)])).0.text, "a\nb");
    }

    #[test]
    fn lists_keep_their_items() {
        let x = json!({});
        let (r, _) = read(&text("Do:onetwoend", &[
            (3, 6, "list", json!({ "ordered": true })), (3, 3, "listItem", x.clone()), (6, 3, "listItem", x.clone()), (1, 6, "bold", x.clone()),
        ]));
        assert_eq!(r.to_html(), "D<b>o:</b><ol><li><b>one</b></li><li><b>t</b>wo</li></ol>end");
        assert_eq!(r.to_plain(), "Do:\n1. one\n2. two\nend");
        let bullets = [(0, 4, "list", json!({ "ordered": false })), (0, 2, "listItem", x.clone()), (2, 2, "listItem", x.clone())];
        assert_eq!(html("a\nb\n", &bullets), "<ul><li>a</li><li>b</li></ul>");
        // An item of no list is a line.
        assert_eq!(html("ab", &[(1, 1, "listItem", x)]), "a<br>b");
    }

    #[test]
    fn mentions_name_the_person() {
        let of = |urn: &str| read(&text("Hello @Ada Lovelace", &[(6, 13, "entity", json!({ "urn": urn }))]));
        let (r, people) = of("urn:li:fsd_profile:ACoAAada");
        assert_eq!(people, vec![("Ada Lovelace".to_string(), "ACoAAada".to_string())]);
        assert!(r.is_plain() && r.text == "Hello @Ada Lovelace");
        assert!(of("urn:li:fsd_company:12").1.is_empty(), "not a person");
    }
}
