//! Slack's names for emoji (":thumbsup:") and the emoji themselves. The table is made from
//! emoji-data (MIT, © Cal Henderson), whose short names are the ones Slack uses: one line per
//! emoji, `code points <tab> "+" when it takes a skin tone <tab> names`.

use std::collections::HashMap;
use std::sync::OnceLock;

const TABLE: &str = include_str!("emoji.tsv");

struct Tables {
    /// Name → (emoji, takes a skin tone).
    by_name: HashMap<&'static str, (String, bool)>,
    /// Emoji without U+FE0F → its first name.
    by_emoji: HashMap<String, &'static str>,
}

fn tables() -> &'static Tables {
    static T: OnceLock<Tables> = OnceLock::new();
    T.get_or_init(|| {
        let mut t = Tables { by_name: HashMap::new(), by_emoji: HashMap::new() };
        for line in TABLE.lines() {
            let mut cols = line.split('\t');
            let (Some(code), Some(tone), Some(names)) = (cols.next(), cols.next(), cols.next()) else { continue };
            let Some(emoji) = from_code_points(code) else { continue };
            for (i, name) in names.split(' ').enumerate() {
                if i == 0 {
                    t.by_emoji.insert(bare(&emoji), name);
                }
                t.by_name.insert(name, (emoji.clone(), tone == "+"));
            }
        }
        t
    })
}

fn bare(s: &str) -> String {
    s.chars().filter(|c| *c != '\u{fe0f}').collect()
}

/// "1f44d-1f3fb" as the emoji.
pub fn from_code_points(s: &str) -> Option<String> {
    let out: Option<String> = s.split('-').map(|p| u32::from_str_radix(p, 16).ok().and_then(char::from_u32)).collect();
    out.filter(|o| !o.is_empty())
}

fn tone(n: u32) -> Option<char> {
    // Slack counts its tones from 2 (light) to 6 (dark).
    (2..=6).contains(&n).then(|| char::from_u32(0x1f3fb + n - 2)).flatten()
}

fn tone_number(c: char) -> Option<u32> {
    let c = c as u32;
    (0x1f3fb..=0x1f3ff).contains(&c).then(|| c - 0x1f3fb + 2)
}

/// The emoji a name means ("wave", "wave::skin-tone-3"); None for a workspace's own emoji.
pub fn emoji_of(name: &str) -> Option<String> {
    let name = name.trim_matches(':');
    let (base, skin) = match name.split_once("::skin-tone-") {
        Some((b, t)) => (b, t.parse::<u32>().ok().and_then(tone)),
        None => (name, None),
    };
    let (emoji, takes) = tables().by_name.get(base)?;
    let Some(t) = skin.filter(|_| *takes) else { return Some(emoji.clone()) };
    // The tone goes right after the first character, in the place of its U+FE0F if it has one.
    let mut cs = emoji.chars();
    let mut out = String::new();
    out.extend(cs.next());
    out.push(t);
    let rest = cs.as_str();
    out.push_str(rest.strip_prefix('\u{fe0f}').unwrap_or(rest));
    Some(out)
}

/// Slack's name for an emoji ("wave::skin-tone-3" with a skin tone).
pub fn name_of(emoji: &str) -> Option<String> {
    let t = tables();
    let plain = bare(emoji);
    if let Some(n) = t.by_emoji.get(&plain) {
        return Some(n.to_string());
    }
    let skin = plain.chars().find_map(tone_number)?;
    let without: String = plain.chars().filter(|c| tone_number(*c).is_none()).collect();
    t.by_emoji.get(&without).map(|n| format!("{n}::skin-tone-{skin}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_emoji_go_both_ways() {
        assert_eq!(emoji_of("thumbsup").as_deref(), Some("👍"));
        assert_eq!(emoji_of("+1").as_deref(), Some("👍"));
        assert_eq!(emoji_of(":heart:").as_deref(), Some("❤️"));
        assert_eq!(emoji_of("wave::skin-tone-3").as_deref(), Some("👋🏼"));
        assert_eq!(emoji_of("point_up::skin-tone-2").as_deref(), Some("☝🏻"), "the tone takes U+FE0F's place");
        assert_eq!(emoji_of("heart::skin-tone-2").as_deref(), Some("❤️"), "no tone where there is none");
        assert_eq!(emoji_of("party-parrot"), None);
        assert_eq!(name_of("👍").as_deref(), Some("+1"));
        assert_eq!(name_of("❤").as_deref(), Some("heart"));
        assert_eq!(name_of("❤️").as_deref(), Some("heart"));
        assert_eq!(name_of("👋🏼").as_deref(), Some("wave::skin-tone-3"));
        assert_eq!(name_of("☝🏻").as_deref(), Some("point_up::skin-tone-2"));
        assert_eq!(name_of("abc"), None);
    }
}
