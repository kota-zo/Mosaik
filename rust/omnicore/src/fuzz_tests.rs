#![allow(dropping_copy_types)]
//! Malformed input from the network must never panic the engine: each parser of what peers
//! and servers send is fed random bytes, random protobuf-shaped bytes and cut or flipped
//! copies of those (a small deterministic fuzzer, run with the unit tests).

use std::panic::{AssertUnwindSafe, catch_unwind};

/// A small deterministic random source (xorshift64*).
pub(crate) struct Rng(u64);

impl Rng {
    pub(crate) fn new(seed: u64) -> Rng {
        Rng(seed | 1)
    }
    pub(crate) fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }
    pub(crate) fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
    fn bytes(&mut self, n: usize) -> Vec<u8> {
        (0..n).map(|_| self.next() as u8).collect()
    }
}

fn varint(mut v: u64, out: &mut Vec<u8>) {
    while v >= 0x80 {
        out.push(v as u8 | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

/// Protobuf-shaped bytes: fields of every wire type, nested messages, lengths sometimes lying.
fn proto(r: &mut Rng, depth: usize) -> Vec<u8> {
    let mut out = Vec::new();
    for _ in 0..r.below(8) {
        let field = 1 + r.below(20) as u64;
        match r.below(6) {
            0 => {
                varint(field << 3, &mut out);
                varint(if r.below(4) == 0 { r.next() } else { r.below(300) as u64 }, &mut out);
            }
            1 => {
                varint(field << 3 | 1, &mut out);
                out.extend(r.bytes(8));
            }
            2 | 3 => {
                let inner = if depth < 4 && r.below(2) == 0 {
                    proto(r, depth + 1)
                } else {
                    let n = r.below(40);
                    r.bytes(n)
                };
                varint(field << 3 | 2, &mut out);
                let len = match r.below(10) {
                    0 => inner.len() as u64 + 1 + r.below(5) as u64,
                    1 => r.next(),
                    _ => inner.len() as u64,
                };
                varint(len, &mut out);
                out.extend(inner);
            }
            4 => {
                varint(field << 3 | 5, &mut out);
                out.extend(r.bytes(4));
            }
            _ => {
                varint(field << 3 | r.below(8) as u64, &mut out);
                let n = r.below(4);
                out.extend(r.bytes(n));
            }
        }
    }
    out
}

/// The inputs a parser is fed: random bytes, protobuf shapes, and cut or flipped copies of
/// `seeds` (real messages from the parser's own tests, when there are some).
pub(crate) fn inputs(seed: u64, seeds: &[Vec<u8>]) -> Vec<Vec<u8>> {
    let mut r = Rng::new(seed);
    let mut out: Vec<Vec<u8>> = vec![vec![], vec![0], vec![0xff; 64], vec![0x0a, 0xff, 0xff, 0xff, 0xff, 0x0f]];
    for _ in 0..1500 {
        let n = r.below(200);
        out.push(r.bytes(n));
        out.push(proto(&mut r, 0));
    }
    for s in seeds {
        out.push(s.clone());
        for _ in 0..300 {
            let mut m = s.clone();
            match r.below(3) {
                0 if !m.is_empty() => m.truncate(r.below(m.len())),
                1 if !m.is_empty() => {
                    for _ in 0..1 + r.below(4) {
                        let i = r.below(m.len());
                        m[i] = r.next() as u8;
                    }
                }
                _ => {
                    let at = r.below(m.len() + 1);
                    let extra = proto(&mut r, 2);
                    m.splice(at..at, extra);
                }
            }
            out.push(m);
        }
    }
    out
}

/// Feeds every input to `f`, and fails naming the parser and the first input that panicked.
pub(crate) fn no_panic(name: &str, seeds: &[Vec<u8>], mut f: impl FnMut(&[u8])) {
    for (i, input) in inputs(name.bytes().fold(7u64, |h, b| h.wrapping_mul(31).wrapping_add(b as u64)), seeds).iter().enumerate() {
        if catch_unwind(AssertUnwindSafe(|| f(input))).is_err() {
            panic!("{name} panicked on input #{i}: {input:02x?}");
        }
    }
}

/// The same for text parsers: random text mixing markup characters, multi-byte characters
/// and line breaks.
pub(crate) fn no_panic_text(name: &str, mut f: impl FnMut(&str)) {
    const PARTS: &[&str] = &[
        "*", "_", "~", "`", "```", "||", "> ", "\n", "\r\n", " ", "\t", "a", "Z", "é", "👍🏽", "\u{200d}", "<", ">", "&", "[", "]", "(", ")", "http://", "https://x.y/",
        "@", "#", ":", ";", "\\", "\"", "BEGIN:VCARD", "END:VCARD", "TEL;TYPE=CELL:", "FN:", "N:", "item1.", "=", "%", "\u{0}", "𝔸", "ـ",
    ];
    let mut r = Rng::new(name.len() as u64 * 7919 + 1);
    for i in 0..4000 {
        let s: String = (0..r.below(30)).map(|_| PARTS[r.below(PARTS.len())]).collect();
        if catch_unwind(AssertUnwindSafe(|| f(&s))).is_err() {
            panic!("{name} panicked on text #{i}: {s:?}");
        }
    }
}

#[test]
fn signal_parsers_never_panic() {
    use crate::signal::*;
    no_panic("session::parse_message", &[], |b| drop(session::parse_message(b)));
    no_panic("session::parse_prekey_message", &[], |b| drop(session::parse_prekey_message(b)));
    no_panic("link::parse_provision", &[], |b| drop(link::parse_provision(b)));
    no_panic("net::decode", &[], |b| drop(net::decode(b)));
    no_panic("retry::parse_decryption_error", &[], |b| drop(retry::parse_decryption_error(b)));
    no_panic("zk::profile_name", &[], |b| drop(zk::profile_name(b)));
    no_panic("zk::decrypt_blob", &[], |b| drop(zk::decrypt_blob(&[7; 32], b)));
    no_panic("content::parse_envelope", &[], |b| drop(content::parse_envelope(b)));
    no_panic("content::Attachment::parse", &[], |b| drop(content::Attachment::parse(b)));
    no_panic("content::parse_data", &[], |b| drop(content::parse_data(b)));
    no_panic("content::parse_sync", &[], |b| drop(content::parse_sync(b)));
    no_panic("content::parse_content", &[], |b| drop(content::parse_content(b)));
    no_panic("content::group_change_title", &[], |b| drop(content::group_change_title(b)));
    no_panic("content::attribute_title", &[], |b| drop(content::attribute_title(b)));
    no_panic("content::parse_contacts", &[], |b| drop(content::parse_contacts(b)));
    no_panic("backup::parse_info", &[], |b| drop(backup::parse_info(b)));
    no_panic("backup::parse_file", &[], |b| drop(backup::parse_file(b)));
    no_panic("backup::parse_frame", &[], |b| drop(backup::parse_frame(b)));
    no_panic("backup::open", &[], |b| drop(backup::open(b, &[1; 32], &[2; 32])));
    no_panic("storage::open", &[], |b| drop(storage::open(&[3; 32], b)));
    no_panic("storage::Manifest::parse", &[], |b| drop(storage::Manifest::parse(b, 1)));
    no_panic("storage::parse_storage_manifest", &[], |b| drop(storage::parse_storage_manifest(b)));
    no_panic("storage::parse_record", &[], |b| drop(storage::parse_record(b)));
    no_panic("storage::parse_items", &[], |b| drop(storage::parse_items(b)));
    no_panic("storage::rewrite", &[], |b| drop(storage::rewrite(b, &[1, 2], b"\x0a\x00")));
    no_panic("crypto::unpad", &[], |b| drop(crypto::unpad(b)));
    no_panic("attach::decrypt", &[], |b| drop(attach::decrypt(b, &[4; 64], &[0; 32], b.len() as u64)));
    no_panic("zkcred::ServerPublic::parse", &[], |b| drop(zkcred::ServerPublic::parse(b)));
    no_panic("zkcred::AuthCredential::from_bytes", &[], |b| drop(zkcred::AuthCredential::from_bytes(b)));
    no_panic("zkcred::Endorsements::from_bytes", &[], |b| drop(zkcred::Endorsements::from_bytes(b)));
    no_panic("extras::parse_pack", &[], |b| drop(extras::parse_pack(b)));
    no_panic("spqr::Pq::recv", &[], |b| drop(spqr::Pq::new(&[5; 32], false).recv(b)));
}

#[test]
fn messenger_parsers_never_panic() {
    use crate::msgr::*;
    no_panic("thrift::Struct::decode", &[], |b| drop(thrift::Struct::decode(b)));
    no_panic("mw::Message::parse", &[], |b| drop(mw::Message::parse(b)));
    no_panic("mw::unwrap", &[], |b| drop(mw::unwrap(b)));
    no_panic("dgw::frames", &[], |b| drop(dgw::frames(b)));
    no_panic("e2ee_proto::MessageTransport::decode", &[], |b| drop(e2ee_proto::MessageTransport::decode(b)));
    no_panic("e2ee_proto::MessageApplication::decode", &[], |b| drop(e2ee_proto::MessageApplication::decode(b)));
    no_panic("e2ee_proto::Consumer::decode", &[], |b| drop(e2ee_proto::Consumer::decode(b)));
    no_panic("e2ee_proto::decode_armadillo", &[], |b| drop(e2ee_proto::decode_armadillo(b)));
    no_panic("labyrinth::decode_backup_message", &[], |b| drop(labyrinth::decode_backup_message(b)));
    no_panic("labyrinth::decrypt_data", &[], |b| drop(labyrinth::decrypt_data(&[6; 32], b, b"")));
}

#[test]
fn snapchat_tiktok_discord_and_sticker_parsers_never_panic() {
    no_panic("snap::story::decode_feed", &[], |b| drop(crate::snap::fuzz::decode_feed(b)));
    no_panic("snap::story::decode_view_history", &[], |b| drop(crate::snap::fuzz::decode_view_history(b)));
    no_panic("snap::chat_text::extract_zip_media", &[], |b| drop(crate::snap::fuzz::extract_zip_media(b)));
    no_panic("snap::chat_text::sniff_mime", &[], |b| drop(crate::snap::fuzz::sniff_mime(b)));
    no_panic("snap::chat_text::decode_envelope", &[], |b| drop(crate::snap::fuzz::decode_envelope(b)));
    no_panic("snap::chat_text::snap_timer", &[], |b| drop(crate::snap::fuzz::snap_timer(b)));
    no_panic("snap::fidelius::batch_reencryption_new_version", &[], |b| drop(crate::snap::fuzz::batch_version(b)));
    no_panic("snap::contacts::public_info_response", &[], |b| drop(crate::snap::fuzz::public_info(b)));
    no_panic("snap::upload::decode_upload_location", &[], |b| drop(crate::snap::fuzz::upload_location(b)));
    no_panic("snap::send_ack::decode_send_ack", &[], |b| drop(crate::snap::fuzz::send_ack(b)));
    no_panic("snap::wire::decode_text_contents", &[], |b| drop(crate::snap::fuzz::text_contents(b)));
    no_panic("snap::wire::chat", &[], |b| drop(crate::snap::fuzz::chat(b)));
    no_panic("tt::pb::fields", &[], |b| drop(crate::tt::pb::fields(b)));
    no_panic("tt::parse_conv", &[], |b| drop(crate::tt::parse_conv(b)));
    no_panic("tt::parse_read_indexes", &[], |b| drop(crate::tt::parse_read_indexes(b)));
    no_panic("tt::parse_message", &[], |b| drop(crate::tt::parse_message(b)));
    no_panic("dc_voice::discovery_response", &[], |b| drop(crate::dc_voice::discovery_response(b)));
    no_panic("dc_voice::is_rtcp", &[], |b| drop(crate::dc_voice::is_rtcp(b)));
    for mode in [crate::dc_voice::Mode::Aes256Gcm, crate::dc_voice::Mode::XChaCha20Poly1305] {
        no_panic("dc_voice::open_rtp", &[], |b| drop(crate::dc_voice::open_rtp(mode, &[8; 32], b)));
    }
    no_panic("dc_voice::read_uleb128", &[], |b| {
        let mut at = 0;
        while at < b.len() && crate::dc_voice::read_uleb128(b, &mut at).is_some() {}
    });
    no_panic("dc_voice::dave_open", &[], |b| drop(crate::dc_voice::dave_open(|_| Some([9; 16]), b)));
    let mut hs = crate::dc_voice::Handshake { server_id: "1".into(), user_id: "2".into(), session_id: "3".into(), token: "t".into(), max_dave: 1, seq_ack: 0 };
    no_panic("dc_voice::Handshake::on_binary", &[], |b| drop(hs.on_binary(b)));
    no_panic("dc_voice::Handshake::on_text", &[], |b| drop(hs.on_text(&String::from_utf8_lossy(b))));
    no_panic("ig::sync::operations", &[], |b| drop(crate::ig::fuzz::operations(b)));
    no_panic("ig::rt::json_in", &[], |b| drop(crate::ig::fuzz::json_in(b)));
    no_panic("ig_call::decode_pubsub", &[], |b| drop(crate::ig::call::fuzz_pubsub(b)));
    no_panic("msgr::vesta::two_fields", &[], |b| drop(crate::msgr::vesta::fuzz_two_fields(b)));
    no_panic("engine_stickers::unzip", &[], |b| drop(crate::engine_stickers::unzip(b)));
}

#[test]
fn text_formats_from_peers_never_panic() {
    no_panic_text("richtext::markers_to_rich", |s| {
        let r = crate::richtext::markers_to_rich(s);
        drop((r.to_html(), r.to_plain(), r.utf16_spans()));
    });
    no_panic_text("richtext::discord_to_rich", |s| {
        let r = crate::richtext::discord_to_rich(s);
        drop((r.to_html(), r.to_plain(), r.utf16_spans()));
    });
    no_panic_text("richtext::markers_to_discord", |s| drop(crate::richtext::markers_to_discord(s)));
    no_panic_text("tg_format::from_markers", |s| {
        let (t, e) = crate::tg_format::from_markers(s);
        drop(crate::tg_format::to_html(&t, &e));
    });
    let mut r = Rng::new(99);
    no_panic_text("tg_format::to_html with odd entities", |s| {
        use crate::tg_format::{Ent, Kind};
        let kinds = [Kind::Bold, Kind::Italic, Kind::Code, Kind::Pre, Kind::Spoiler, Kind::Blockquote, Kind::Link("https://x".into())];
        let ents: Vec<Ent> = (0..r.below(6)).map(|_| Ent { kind: kinds[r.below(kinds.len())].clone(), offset: r.below(40), length: r.below(40) }).collect();
        drop(crate::tg_format::to_html(s, &ents));
    });
    no_panic_text("wa::cards::parse_vcard", |s| drop(crate::wa::fuzz_vcard(s)));
    no_panic_text("wa::extras::page_meta", |s| drop(crate::wa::fuzz_page_meta(&format!("<head><meta property=\"og:title\" content=\"{s}\"><title>{s}</title><meta {s}></head>"))));
    no_panic_text("polls::parse_iso_ms", |s| drop(crate::polls::parse_iso_ms(&format!("2026-12-07T10:00:00{s}"))));
    no_panic_text("names::format_phone", |s| drop(crate::names::format_phone(&format!("+{s}"))));
    no_panic_text("names::usable", |s| drop(crate::names::usable(s, "whatsapp")));
    no_panic_text("fts::fts_query", |s| drop(crate::fts::fts_query(s)));
    no_panic_text("crash::scrub", |s| drop(crate::crash::scrub(s)));
    no_panic_text("link::QrOffer::parse", |s| drop(crate::link::QrOffer::parse(&format!("mosaik://pair?{s}"))));
}
