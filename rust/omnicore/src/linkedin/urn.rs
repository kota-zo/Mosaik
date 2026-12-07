//! LinkedIn's identifiers: `urn:li:<type>:<id>`, the id sometimes a tuple in parentheses
//! (`urn:li:msg_conversation:(urn:li:fsd_profile:ME,2-abc)`), and how they are written in
//! URLs (Rest.li 2.0: the URNs percent-encoded, the record and list syntax around them kept).

use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};

/// Everything but the unreserved characters is escaped (`:` `(` `,` `)` too).
const COMPONENT: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'_').remove(b'.').remove(b'~');

/// A URN as (prefix, id): the prefix runs to the last `:` outside parentheses; the id is the
/// tuple in parentheses or the last segment. None for what isn't a URN.
pub fn split(urn: &str) -> Option<(&str, &str)> {
    if !urn.starts_with("urn:") {
        return None;
    }
    let mut depth = 0i32;
    let mut cut = None;
    for (i, c) in urn.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            ':' if depth == 0 => cut = Some(i),
            _ => {}
        }
    }
    let i = cut?;
    let (prefix, id) = (&urn[..i], &urn[i + 1..]);
    (!id.is_empty()).then_some((prefix, id))
}

/// The elements of a tuple id (`(a,b)` → [a, b]), split at its top-level commas.
pub fn tuple(id: &str) -> Vec<&str> {
    let Some(inner) = id.strip_prefix('(').and_then(|s| s.strip_suffix(')')) else { return vec![id] };
    let mut out = vec![];
    let (mut depth, mut start) = (0i32, 0usize);
    for (i, c) in inner.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            ',' if depth == 0 => {
                out.push(&inner[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(&inner[start..]);
    out
}

/// The type of a URN ("fsd_profile", "msg_conversation"): the segment before the id.
#[cfg(test)]
pub fn kind(urn: &str) -> Option<&str> {
    split(urn).map(|(p, _)| p.rsplit(':').next().unwrap_or(p))
}

/// A member's profile ID from any URN that ends with one (`fsd_profile`, `fs_miniProfile`,
/// `msg_messagingParticipant:urn:li:fsd_profile:…`); a plain ID is returned as is.
pub fn profile_id(urn: &str) -> String {
    match split(urn) {
        Some((_, id)) if !id.starts_with('(') => id.to_string(),
        Some(_) => String::new(),
        None => urn.to_string(),
    }
}

pub fn profile(id: &str) -> String {
    format!("urn:li:fsd_profile:{id}")
}

/// A member as a participant of a conversation (removal, reply's original sender).
pub fn participant(id: &str) -> String {
    format!("urn:li:msg_messagingParticipant:urn:li:fsd_profile:{id}")
}

/// The mailbox of the member `me`.
pub fn mailbox(me: &str) -> String {
    profile(me)
}

#[cfg(test)]
pub fn conversation(me: &str, thread: &str) -> String {
    format!("urn:li:msg_conversation:({},{thread})", profile(me))
}

#[cfg(test)]
pub fn message(me: &str, id: &str) -> String {
    format!("urn:li:msg_message:({},{id})", profile(me))
}

/// The thread ID of a conversation URN (its second element): the same in every mailbox.
#[cfg(test)]
pub fn thread_of(conv: &str) -> Option<String> {
    let (_, id) = split(conv)?;
    let t = tuple(id);
    (t.len() >= 2).then(|| t[t.len() - 1].to_string())
}

/// The mailbox owner of a conversation or message URN (its first element's profile ID).
pub fn owner_of(urn: &str) -> Option<String> {
    let (_, id) = split(urn)?;
    let t = tuple(id);
    (t.len() >= 2).then(|| profile_id(t[0]))
}

/// A URN or cursor as a query component (`:` → `%3A`, `(` → `%28`…).
pub fn enc(s: &str) -> String {
    utf8_percent_encode(s, COMPONENT).to_string()
}

/// A Rest.li record `(k:v,k:v)`; values are written as given (encode them first), empty ones
/// left out.
pub fn record(pairs: &[(&str, String)]) -> String {
    let parts: Vec<String> = pairs.iter().filter(|(_, v)| !v.is_empty()).map(|(k, v)| format!("{k}:{v}")).collect();
    format!("({})", parts.join(","))
}

/// A Rest.li list of URNs, each encoded: `List(a,b)`.
pub fn list(urns: &[&str]) -> String {
    format!("List({})", urns.iter().map(|u| enc(u)).collect::<Vec<_>>().join(","))
}

/// The public link of a shared feed post (`urn:li:fsd_update:(urn:li:activity:<id>,…)`).
pub fn feed_link(update: &str) -> Option<String> {
    let (_, id) = split(update)?;
    let first = *tuple(id).first()?;
    first.starts_with("urn:li:activity:").then(|| format!("https://www.linkedin.com/feed/update/{first}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ME: &str = "ACoAAA1b2c3d4e5f6g7h8i9j0kLmNoPqRsTuVwX";

    #[test]
    fn urns_split_into_prefix_and_id() {
        assert_eq!(split("urn:li:fsd_profile:ACoAA1"), Some(("urn:li:fsd_profile", "ACoAA1")));
        let conv = conversation(ME, "2-AbCd==");
        assert_eq!(conv, format!("urn:li:msg_conversation:(urn:li:fsd_profile:{ME},2-AbCd==)"));
        assert_eq!(split(&conv).unwrap().0, "urn:li:msg_conversation");
        assert_eq!(tuple(split(&conv).unwrap().1), vec![format!("urn:li:fsd_profile:{ME}").as_str(), "2-AbCd=="]);
        assert_eq!(kind(&conv), Some("msg_conversation"));
        assert_eq!(thread_of(&conv).as_deref(), Some("2-AbCd=="));
        assert_eq!(owner_of(&conv).as_deref(), Some(ME));
        assert_eq!(owner_of(&message(ME, "2-XyZ==")).as_deref(), Some(ME));
        assert_eq!(split("not a urn"), None);
        assert_eq!(split("urn:li:x:"), None);
        assert_eq!(tuple("plain"), vec!["plain"]);
    }

    #[test]
    fn profile_ids_come_out_of_every_form() {
        assert_eq!(profile_id(&profile("ACoAA9")), "ACoAA9");
        assert_eq!(profile_id("urn:li:fs_miniProfile:ACoAA9"), "ACoAA9");
        assert_eq!(profile_id(&participant("ACoAA9")), "ACoAA9");
        assert_eq!(kind(&participant("ACoAA9")), Some("fsd_profile"));
        assert_eq!(profile_id("ACoAA9"), "ACoAA9");
        assert_eq!(profile_id(&conversation(ME, "2-x")), "");
    }

    #[test]
    fn urns_are_encoded_inside_restli_syntax() {
        let conv = conversation("ME", "2-AbCd==");
        assert_eq!(enc(&conv), "urn%3Ali%3Amsg_conversation%3A%28urn%3Ali%3Afsd_profile%3AME%2C2-AbCd%3D%3D%29");
        assert_eq!(
            record(&[("mailboxUrn", enc(&mailbox("ME"))), ("count", "20".into()), ("nextCursor", String::new())]),
            "(mailboxUrn:urn%3Ali%3Afsd_profile%3AME,count:20)"
        );
        assert_eq!(list(&["urn:li:a:1", "urn:li:b:(x,y)"]), "List(urn%3Ali%3Aa%3A1,urn%3Ali%3Ab%3A%28x%2Cy%29)");
        assert_eq!(enc("a b+c"), "a%20b%2Bc");
    }

    #[test]
    fn a_shared_post_has_its_public_link() {
        assert_eq!(
            feed_link("urn:li:fsd_update:(urn:li:activity:7123,MESSAGING_RESHARE,EMPTY,DEFAULT,false)").as_deref(),
            Some("https://www.linkedin.com/feed/update/urn:li:activity:7123")
        );
        assert_eq!(feed_link("urn:li:fsd_update:(urn:li:other:1,X)"), None);
    }
}
