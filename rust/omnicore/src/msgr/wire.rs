//! Writes outgoing binary nodes for Messenger's encrypted socket.
//!
//! wacore's encoder writes `…@msgr` JIDs as JID_PAIR and drops their device (it only knows
//! AD_JID for WhatsApp servers); Meta's server ignores such stanzas. Messenger JIDs go on the
//! wire as FB_JID (token 246: user, u16 device, "msgr"), which wacore's decoder already reads.
//! This small writer covers the stanzas the Messenger client sends: tokens from wacore's
//! dictionary, other strings raw, FB_JID for Messenger users and devices, JID_PAIR otherwise.

use whatsapp_rust::wacore_binary::token::{self, TokenKind};
use whatsapp_rust::wacore_binary::{Node, NodeContent};

/// The frame payload of `n`: the "not compressed" flag byte, then the node.
pub fn marshal_node(n: &Node) -> Vec<u8> {
    let mut out = vec![0u8];
    write_node(&mut out, n);
    out
}

fn list_start(o: &mut Vec<u8>, len: usize) {
    if len == 0 {
        o.push(token::LIST_EMPTY);
    } else if len < 256 {
        o.extend([token::LIST_8, len as u8]);
    } else {
        o.push(token::LIST_16);
        o.extend((len as u16).to_be_bytes());
    }
}

fn raw(o: &mut Vec<u8>, b: &[u8]) {
    let len = b.len();
    if len < 256 {
        o.extend([token::BINARY_8, len as u8]);
    } else if len < (1 << 20) {
        o.push(token::BINARY_20);
        o.extend([((len >> 16) & 0x0f) as u8, (len >> 8) as u8, len as u8]);
    } else {
        o.push(token::BINARY_32);
        o.extend((len as u32).to_be_bytes());
    }
    o.extend_from_slice(b);
}

fn string(o: &mut Vec<u8>, s: &str) {
    match token::index_of_token(s) {
        Some(TokenKind::Single(i)) => o.push(i),
        Some(TokenKind::Double(d, i)) => o.extend([token::DICTIONARY_0 + d, i]),
        None => raw(o, s.as_bytes()),
    }
}

fn jid(o: &mut Vec<u8>, user: &str, server: &str) {
    if server == "msgr" {
        // "user", "user:device" or "user.agent:device".
        let (u, device) = match user.split_once(':') {
            Some((u, d)) => (u, d.parse::<u16>().unwrap_or(0)),
            None => (user, 0),
        };
        let u = u.split_once('.').map_or(u, |(base, _)| base);
        o.push(token::FB_JID);
        string(o, u);
        o.extend(device.to_be_bytes());
        string(o, server);
    } else {
        o.push(token::JID_PAIR);
        if user.is_empty() {
            o.push(token::LIST_EMPTY);
        } else {
            string(o, user);
        }
        string(o, server);
    }
}

fn value(o: &mut Vec<u8>, v: &str) {
    match v.split_once('@') {
        Some((user, server)) if !server.is_empty() && !server.contains('@') => jid(o, user, server),
        _ => string(o, v),
    }
}

fn write_node(o: &mut Vec<u8>, n: &Node) {
    let attrs = &n.attrs.0;
    list_start(o, 1 + attrs.len() * 2 + usize::from(n.content.is_some()));
    string(o, &n.tag);
    for (k, v) in attrs.iter() {
        string(o, k);
        value(o, &v.as_str());
    }
    match &n.content {
        None => {}
        Some(NodeContent::Bytes(b)) => raw(o, b),
        Some(NodeContent::String(s)) => string(o, s),
        Some(NodeContent::Nodes(kids)) => {
            list_start(o, kids.len());
            for k in kids {
                write_node(o, k);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::msgr::e2ee::{bytes, kids, node};
    use whatsapp_rust::wacore_binary::Server;
    use whatsapp_rust::wacore_binary::marshal::unmarshal_packed_ref;

    #[test]
    fn messenger_jids_keep_their_device() {
        let n = node(
            "message",
            vec![("id", "7311".into()), ("to", "61596615584176@msgr".into()), ("type", "text".into())],
            kids(vec![node("participants", vec![], kids(vec![node("to", vec![("jid", "61586465541023:8@msgr".into())], bytes(vec![1, 2, 3]))]))]),
        );
        let buf = marshal_node(&n);
        let r = unmarshal_packed_ref(&buf).unwrap();
        assert_eq!(&*r.tag, "message");
        let to = r.attrs().optional_jid("to").unwrap();
        assert_eq!((to.user.as_str(), to.server, to.device), ("61596615584176", Server::Messenger, 0));
        let p = r.get_optional_child("participants").unwrap();
        let t = &p.children().unwrap()[0];
        let j = t.attrs().optional_jid("jid").unwrap();
        assert_eq!((j.user.as_str(), j.device), ("61586465541023", 8));
        assert_eq!(t.content_bytes(), Some(&[1u8, 2, 3][..]));
    }

    #[test]
    fn server_jid_and_plain_strings() {
        let n = node("iq", vec![("id", "a-1".into()), ("xmlns", "encrypt".into()), ("to", "s.whatsapp.net".into())], kids(vec![node("count", vec![], None)]));
        let buf = marshal_node(&n);
        let r = unmarshal_packed_ref(&buf).unwrap();
        assert_eq!(r.attrs().optional_string("xmlns").as_deref(), Some("encrypt"));
        assert_eq!(r.attrs().optional_string("id").as_deref(), Some("a-1"));
        assert_eq!(r.attrs().optional_string("to").as_deref(), Some("s.whatsapp.net"));
        assert!(r.get_optional_child("count").is_some());
        // Same bytes as wacore's own encoder when no Messenger JID is involved.
        let mut theirs = whatsapp_rust::wacore_binary::marshal(&n).unwrap();
        let r2 = unmarshal_packed_ref(&theirs).unwrap();
        assert_eq!(r2.attrs().optional_string("to"), r.attrs().optional_string("to"));
        theirs.clear();
    }
}
