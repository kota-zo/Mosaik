//! Friends' stories, read as Snapchat Web reads them (captured with the lab's second account,
//! 1 Dec 2026; field numbers from the web client's own message tables).
//!
//! These endpoints are plain protobuf over POST (no gRPC-Web frame), with the same bearer and
//! nonce cookie as the messaging service:
//!   /df-mixer-prod/soma/batch_stories          friends' stories and the account's own
//!   /readreceipt-server/viewhistory            which story snaps this account already watched
//!   /readreceipt-indexer/batchuploadreadreceipts  "watched" for one snap (sent only when a
//!                                                 story is shown and ghost mode is off)
//!
//! A friend's story is a list of snaps; each snap's media is AES-256-CBC with the key and IV
//! that come with it (as chat Snaps), at an HTTPS Bolt CDN address.
use super::wire::{put_bytes, put_num, raw_id};

pub(super) const FEED_PATH: &str = "/df-mixer-prod/soma/batch_stories";
pub(super) const VIEW_HISTORY_PATH: &str = "/readreceipt-server/viewhistory";
pub(super) const READ_RECEIPTS_PATH: &str = "/readreceipt-indexer/batchuploadreadreceipts";

const APP_VERSION: &str = crate::client_id::SNAPCHAT_WEB_VERSION;
// Request origins as the web client names them: the stories mixer wants "Snapchat Web", the
// read-receipt services "Snapchat app".
const ORIGIN_WEB: u64 = 19;
const ORIGIN_APP: u64 = 1;
const TRIGGER_APP_OPEN: u64 = 1;
const FEED_FRIEND_STORIES: u64 = 5;
const FEED_MY_STORIES: u64 = 6;
const STORY_TYPE_USER: u64 = 1;
const STORY_TYPE_GROUP: u64 = 2;
const LINK_FRIEND: u64 = 1;
const OS_WEB: u64 = 3;
const BUILD_PROD: u64 = 1;
const CAMEOS_RESTRICTED: u64 = 1;

type Res<T> = Result<T, &'static str>;

/// A request id in the web client's form ("dweb-" and 8 hex digits).
pub(super) fn request_id() -> String {
    let mut r = [0u8; 4];
    let _ = getrandom::getrandom(&mut r);
    format!("dweb-{}", r.iter().map(|b| format!("{b:02x}")).collect::<String>())
}

fn packed(values: &[u64]) -> Vec<u8> {
    let mut out = Vec::new();
    for v in values {
        let mut n = *v;
        while n >= 128 {
            out.push((n as u8) | 128);
            n >>= 7;
        }
        out.push(n as u8);
    }
    out
}

/// A user id as the read-receipt services carry it: two fixed64, the UUID's high and low halves.
fn put_halves(out: &mut Vec<u8>, tag: u32, uuid: &str) -> Res<()> {
    let raw = raw_id(uuid)?;
    let mut inner = Vec::with_capacity(18);
    inner.push(9); // field 1, fixed64
    inner.extend(u64::from_be_bytes(raw[..8].try_into().unwrap()).to_le_bytes());
    inner.push(17); // field 2, fixed64
    inner.extend(u64::from_be_bytes(raw[8..].try_into().unwrap()).to_le_bytes());
    put_bytes(out, tag, &inner);
    Ok(())
}

/// The friends' stories and the account's own, as Snapchat Web asks for them on opening.
pub(super) fn feed_request(me: &str, locale: &str, now_ms: i64, rid: &str) -> Res<Vec<u8>> {
    raw_id(me)?;
    let mut app = Vec::new();
    put_bytes(&mut app, 1, APP_VERSION.as_bytes());
    put_num(&mut app, 5, BUILD_PROD);
    put_num(&mut app, 3, OS_WEB);
    let mut client = Vec::new();
    put_bytes(&mut client, 1, me.as_bytes());
    put_bytes(&mut client, 2, &app);
    put_bytes(&mut client, 5, locale.as_bytes());
    put_bytes(&mut client, 8, &[]);
    put_bytes(&mut client, 20, &[]);
    put_num(&mut client, 27, CAMEOS_RESTRICTED);
    let mut out = Vec::new();
    put_bytes(&mut out, 1, rid.as_bytes());
    put_num(&mut out, 2, now_ms as u64);
    put_num(&mut out, 3, ORIGIN_WEB);
    put_bytes(&mut out, 4, &client);
    put_num(&mut out, 5, TRIGGER_APP_OPEN);
    put_num(&mut out, 12, FEED_FRIEND_STORIES);
    put_bytes(&mut out, 18, &packed(&[FEED_FRIEND_STORIES, FEED_MY_STORIES]));
    Ok(out)
}

fn read_metadata(me: &str, now_ms: i64, rid: &str) -> Res<Vec<u8>> {
    let mut client = Vec::new();
    put_halves(&mut client, 1, me)?;
    let mut out = Vec::new();
    put_bytes(&mut out, 1, rid.as_bytes());
    put_num(&mut out, 2, now_ms as u64);
    put_num(&mut out, 3, ORIGIN_APP);
    put_bytes(&mut out, 4, &client);
    Ok(out)
}

/// Which story snaps this account watched already (friends' and group stories).
pub(super) fn view_history_request(me: &str, now_ms: i64, rid: &str) -> Res<Vec<u8>> {
    let mut out = read_metadata(me, now_ms, rid)?;
    put_bytes(&mut out, 5, &packed(&[STORY_TYPE_USER, STORY_TYPE_GROUP]));
    Ok(out)
}

/// One snap of a friend's story watched from `viewed_at_ms` on.
pub(super) struct Receipt<'a> {
    pub snap_id: &'a str,
    pub owner: &'a str,
    pub created_ms: i64,
    pub expires_ms: i64,
    pub viewed_at_ms: i64,
}

/// "Watched" for snaps of friends' stories, as the web client sends it when one is shown.
pub(super) fn read_receipts_request(me: &str, now_ms: i64, rid: &str, receipts: &[Receipt<'_>]) -> Res<Vec<u8>> {
    let mut out = Vec::new();
    put_bytes(&mut out, 1, &read_metadata(me, now_ms, rid)?);
    for r in receipts {
        if r.snap_id.is_empty() || r.snap_id.len() > 200 {
            return Err("invalid story snap id");
        }
        let mut one = Vec::new();
        put_bytes(&mut one, 1, r.snap_id.as_bytes());
        put_halves(&mut one, 2, r.owner)?;
        put_halves(&mut one, 3, me)?;
        put_num(&mut one, 4, LINK_FRIEND);
        put_num(&mut one, 5, r.expires_ms.max(0) as u64);
        put_num(&mut one, 6, r.viewed_at_ms.max(0) as u64);
        // Not saved, screenshotted, recorded or watched again: every flag false.
        put_bytes(&mut one, 7, &[]);
        put_num(&mut one, 8, STORY_TYPE_USER);
        put_num(&mut one, 10, r.created_ms.max(0) as u64);
        put_bytes(&mut out, 2, &one);
    }
    Ok(out)
}

// ---- Reading the answers ----

#[derive(Clone, Copy)]
enum F<'a> {
    V(u64),
    B(&'a [u8]),
    X64(u64),
    X32,
}

fn fields(mut b: &[u8]) -> Res<Vec<(u32, F<'_>)>> {
    fn varint(b: &mut &[u8]) -> Res<u64> {
        let mut v = 0u64;
        for shift in (0..64).step_by(7) {
            let (&c, rest) = b.split_first().ok_or("truncated story field")?;
            *b = rest;
            v |= u64::from(c & 127) << shift;
            if c < 128 {
                return Ok(v);
            }
        }
        Err("invalid story varint")
    }
    let mut out = Vec::new();
    while !b.is_empty() {
        let tag = varint(&mut b)?;
        let n = u32::try_from(tag >> 3).map_err(|_| "invalid story field")?;
        if n == 0 {
            return Err("invalid story field");
        }
        let v = match tag & 7 {
            0 => F::V(varint(&mut b)?),
            1 => {
                let (x, rest) = b.split_at_checked(8).ok_or("truncated story field")?;
                b = rest;
                F::X64(u64::from_le_bytes(x.try_into().unwrap()))
            }
            2 => {
                let len = usize::try_from(varint(&mut b)?).map_err(|_| "story field too large")?;
                let (x, rest) = b.split_at_checked(len).ok_or("truncated story field")?;
                b = rest;
                F::B(x)
            }
            5 => {
                b = b.get(4..).ok_or("truncated story field")?;
                F::X32
            }
            _ => return Err("unsupported story wire type"),
        };
        out.push((n, v));
    }
    Ok(out)
}

fn msg<'a>(fs: &[(u32, F<'a>)], n: u32) -> Option<&'a [u8]> {
    fs.iter().rev().find_map(|(k, v)| match (k, v) {
        (k, F::B(b)) if *k == n => Some(*b),
        _ => None,
    })
}

fn all<'a, 'b>(fs: &'b [(u32, F<'a>)], n: u32) -> impl Iterator<Item = &'a [u8]> + 'b {
    fs.iter().filter_map(move |(k, v)| match v {
        F::B(b) if *k == n => Some(*b),
        _ => None,
    })
}

fn text(fs: &[(u32, F<'_>)], n: u32) -> String {
    msg(fs, n).and_then(|b| std::str::from_utf8(b).ok()).unwrap_or_default().to_string()
}

fn num(fs: &[(u32, F<'_>)], n: u32) -> u64 {
    fs.iter().rev().find_map(|(k, v)| match v {
        F::V(x) if *k == n => Some(*x),
        _ => None,
    }).unwrap_or(0)
}

fn double(fs: &[(u32, F<'_>)], n: u32) -> f64 {
    fs.iter().rev().find_map(|(k, v)| match v {
        F::X64(x) if *k == n => Some(f64::from_bits(*x)),
        _ => None,
    }).unwrap_or(0.0)
}

/// A user id written as two fixed64 halves.
#[cfg(test)]
fn halves(b: &[u8]) -> Option<String> {
    let fs = fields(b).ok()?;
    let get = |n| fs.iter().find_map(|(k, v)| match v {
        F::X64(x) if *k == n => Some(*x),
        _ => None,
    });
    let (hi, lo) = (get(1).unwrap_or(0), get(2).unwrap_or(0));
    let mut raw = [0u8; 16];
    raw[..8].copy_from_slice(&hi.to_be_bytes());
    raw[8..].copy_from_slice(&lo.to_be_bytes());
    super::wire::uuid_string(&raw)
}

fn is_uuid(s: &str) -> bool {
    raw_id(s).is_ok()
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Kind {
    Image,
    Video,
    Gif,
}

#[derive(Debug, Clone)]
pub(crate) struct StorySnap {
    pub id: String,
    pub created_ms: i64,
    pub expires_ms: i64,
    pub kind: Kind,
    /// HTTPS Bolt address of the encrypted media; empty when only a content object came.
    pub media_url: String,
    pub key: String,
    pub iv: String,
    pub duration_s: f64,
    pub infinite: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct StoryGroup {
    /// The poster's Snapchat user id (UUID).
    pub owner: String,
    pub username: String,
    pub display_name: String,
    /// The account's own story (from the "my stories" part of the answer).
    pub mine: bool,
    pub snaps: Vec<StorySnap>,
}

fn kind_of(media_type: u64) -> Kind {
    // The web client's media types: images (plain and from devices), GIFs, the rest videos.
    match media_type {
        0 | 10 | 11 | 16 | 21 | 24 => Kind::Image,
        7 => Kind::Gif,
        _ => Kind::Video,
    }
}

fn snap_of(b: &[u8]) -> Res<Option<StorySnap>> {
    let fs = fields(b)?;
    let id = text(&fs, 1);
    let Some(media) = msg(&fs, 2) else { return Ok(None) };
    let m = fields(media)?;
    if id.is_empty() {
        return Ok(None);
    }
    let media_url = text(&m, 2);
    Ok(Some(StorySnap {
        id,
        created_ms: num(&fs, 3) as i64,
        expires_ms: num(&fs, 4) as i64,
        kind: kind_of(num(&m, 1)),
        media_url: if media_url.starts_with("https://") { media_url } else { String::new() },
        key: text(&m, 5),
        iv: text(&m, 4),
        duration_s: double(&m, 7),
        infinite: num(&m, 8) != 0,
    }))
}

/// One story card (a friend's, or the account's own).
fn card_of(b: &[u8], mine: bool) -> Res<Option<StoryGroup>> {
    let fs = fields(b)?;
    // Friends' and own stories come as the "user story" card; others (public, Spotlight,
    // saved) are not part of the friends' row.
    let Some(card) = msg(&fs, 36) else { return Ok(None) };
    let c = fields(card)?;
    let user = msg(&c, 5).map(fields).transpose()?.unwrap_or_default();
    let mut owner = text(&user, 1);
    if !is_uuid(&owner) {
        // The poster also comes inside each snap (its creator).
        owner = all(&c, 1)
            .filter_map(|s| fields(s).ok())
            .find_map(|s| msg(&s, 8).and_then(|cr| fields(cr).ok()).map(|cr| text(&cr, 1)).filter(|id| is_uuid(id)))
            .unwrap_or_default();
    }
    let mut snaps = Vec::new();
    for s in all(&c, 1) {
        if let Some(snap) = snap_of(s)? {
            snaps.push(snap);
        }
    }
    if snaps.is_empty() || !mine && !is_uuid(&owner) {
        return Ok(None);
    }
    snaps.sort_by_key(|s| s.created_ms);
    Ok(Some(StoryGroup {
        owner: owner.to_ascii_lowercase(),
        username: text(&user, 2),
        display_name: text(&user, 3),
        mine,
        snaps,
    }))
}

/// The stories in a `batch_stories` answer: friends' first, then the account's own.
pub(crate) fn decode_feed(body: &[u8]) -> Res<Vec<StoryGroup>> {
    let top = fields(body)?;
    let mut out = Vec::new();
    for part in all(&top, 3) {
        let p = fields(part)?;
        let feed = msg(&p, 10).map(fields).transpose()?.map(|m| num(&m, 1)).unwrap_or(0);
        let mine = match feed {
            FEED_FRIEND_STORIES => false,
            FEED_MY_STORIES => true,
            _ => continue,
        };
        let Some(stream) = msg(&p, 3) else { continue };
        for card in all(&fields(stream)?, 3) {
            // A card that can't be read is left out alone.
            match card_of(card, mine) {
                Ok(g) => out.extend(g),
                Err(e) => log::warn!("snapchat stories: a card can't be read: {e}"),
            }
        }
    }
    Ok(out)
}

/// The story snaps already watched, with when (`viewhistory` answer).
pub(crate) fn decode_view_history(body: &[u8]) -> Res<Vec<(String, i64)>> {
    let top = fields(body)?;
    let mut out = Vec::new();
    for h in all(&top, 2) {
        let f = fields(h)?;
        let id = text(&f, 1);
        if !id.is_empty() {
            out.push((id, num(&f, 7) as i64));
        }
    }
    Ok(out)
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    const ME: &str = "0a1b2c3d-0000-4000-8000-00000000000a";
    const FRIEND: &str = "11111111-2222-4333-8444-555555555555";

    pub(crate) fn snap_bytes(id: &str, created: u64, media_type: u64, url: &str) -> Vec<u8> {
        let mut media = Vec::new();
        if media_type != 0 {
            put_num(&mut media, 1, media_type);
        }
        put_bytes(&mut media, 2, url.as_bytes());
        put_bytes(&mut media, 3, b"media-id");
        put_bytes(&mut media, 4, b"AAAAAAAAAAAAAAAAAAAAAA==");
        put_bytes(&mut media, 5, b"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=");
        media.push(7 << 3 | 1);
        media.extend(5.0f64.to_bits().to_le_bytes());
        let mut s = Vec::new();
        put_bytes(&mut s, 1, id.as_bytes());
        put_bytes(&mut s, 2, &media);
        put_num(&mut s, 3, created);
        put_num(&mut s, 4, created + 86_400_000);
        s
    }

    pub(crate) fn feed_bytes(owner: &str, username: &str, snaps: &[Vec<u8>], feed: u64) -> Vec<u8> {
        let mut user = Vec::new();
        put_bytes(&mut user, 1, owner.as_bytes());
        put_bytes(&mut user, 2, username.as_bytes());
        let mut card = Vec::new();
        for s in snaps {
            put_bytes(&mut card, 1, s);
        }
        put_bytes(&mut card, 5, &user);
        let mut wrapper = Vec::new();
        put_bytes(&mut wrapper, 1, b"story-id");
        put_bytes(&mut wrapper, 36, &card);
        put_num(&mut wrapper, 49, feed);
        let mut stream = Vec::new();
        put_bytes(&mut stream, 3, &wrapper);
        let mut meta = Vec::new();
        put_num(&mut meta, 1, feed);
        let mut part = Vec::new();
        put_bytes(&mut part, 1, b"dweb-00000000");
        put_bytes(&mut part, 3, &stream);
        put_bytes(&mut part, 10, &meta);
        let mut top = Vec::new();
        put_bytes(&mut top, 1, b"dweb-00000000");
        put_bytes(&mut top, 3, &part);
        top
    }

    #[test]
    fn feed_request_matches_the_web_clients_shape() {
        let body = feed_request(ME, "fr-FR", 1_796_156_666_829, "dweb-a3d07989").unwrap();
        let top = fields(&body).unwrap();
        assert_eq!(text(&top, 1), "dweb-a3d07989");
        assert_eq!(num(&top, 3), 19);
        assert_eq!(num(&top, 5), 1);
        assert_eq!(num(&top, 12), 5);
        assert_eq!(msg(&top, 18).unwrap(), &[5, 6]);
        let client = fields(msg(&top, 4).unwrap()).unwrap();
        assert_eq!(text(&client, 1), ME);
        assert_eq!(text(&client, 5), "fr-FR");
        assert_eq!(num(&client, 27), 1);
        let app = fields(msg(&client, 2).unwrap()).unwrap();
        assert_eq!((text(&app, 1).as_str(), num(&app, 3), num(&app, 5)), (APP_VERSION, 3, 1));
        assert!(feed_request("not-a-uuid", "fr-FR", 0, "x").is_err());
    }

    #[test]
    fn ids_go_as_high_and_low_halves() {
        let body = view_history_request(FRIEND, 1, "r").unwrap();
        let top = fields(&body).unwrap();
        let client = fields(msg(&top, 4).unwrap()).unwrap();
        assert_eq!(halves(msg(&client, 1).unwrap()).unwrap(), FRIEND);
        assert_eq!(num(&top, 3), 1);
        assert_eq!(msg(&top, 5).unwrap(), &[1, 2]);
    }

    #[test]
    fn a_read_receipt_names_the_snap_its_owner_and_the_viewer() {
        let r = Receipt { snap_id: "snap-1", owner: FRIEND, created_ms: 10, expires_ms: 20, viewed_at_ms: 15 };
        let body = read_receipts_request(ME, 99, "dweb-1", &[r]).unwrap();
        let top = fields(&body).unwrap();
        let meta = fields(msg(&top, 1).unwrap()).unwrap();
        assert_eq!(text(&meta, 1), "dweb-1");
        let one = fields(msg(&top, 2).unwrap()).unwrap();
        assert_eq!(text(&one, 1), "snap-1");
        assert_eq!(halves(msg(&one, 2).unwrap()).unwrap(), FRIEND);
        assert_eq!(halves(msg(&one, 3).unwrap()).unwrap(), ME);
        assert_eq!((num(&one, 4), num(&one, 5), num(&one, 6), num(&one, 8), num(&one, 10)), (1, 20, 15, 1, 10));
        assert!(read_receipts_request(ME, 1, "x", &[Receipt { snap_id: "", owner: FRIEND, created_ms: 0, expires_ms: 0, viewed_at_ms: 0 }]).is_err());
        assert!(read_receipts_request(ME, 1, "x", &[Receipt { snap_id: "s", owner: "bad", created_ms: 0, expires_ms: 0, viewed_at_ms: 0 }]).is_err());
    }

    #[test]
    fn reads_friends_stories_in_order_with_their_media() {
        let late = snap_bytes("snap-b", 2_000, 1, "https://bolt-gcdn.sc-cdn.net/bg/abc.1025?x=1");
        let early = snap_bytes("snap-a", 1_000, 0, "https://bolt-gcdn.sc-cdn.net/bg/def.1025");
        let body = feed_bytes(FRIEND, "friend", &[late, early], 5);
        let groups = decode_feed(&body).unwrap();
        assert_eq!(groups.len(), 1);
        let g = &groups[0];
        assert_eq!((g.owner.as_str(), g.username.as_str(), g.mine), (FRIEND, "friend", false));
        assert_eq!(g.snaps.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), ["snap-a", "snap-b"]);
        assert_eq!(g.snaps[0].kind, Kind::Image);
        assert_eq!(g.snaps[1].kind, Kind::Video);
        assert_eq!(g.snaps[0].expires_ms, 1_000 + 86_400_000);
        assert_eq!(g.snaps[0].key.len(), 44);
        assert_eq!(g.snaps[0].iv.len(), 24);
        assert!((g.snaps[0].duration_s - 5.0).abs() < 1e-9);
        // Own stories are told apart; other feeds (Spotlight) are left out.
        let own = decode_feed(&feed_bytes(ME, "me", &[snap_bytes("mine", 1, 0, "https://bolt-gcdn.sc-cdn.net/bg/x")], 6)).unwrap();
        assert!(own[0].mine);
        assert!(decode_feed(&feed_bytes(FRIEND, "f", &[snap_bytes("s", 1, 0, "https://x/y")], 1)).unwrap().is_empty());
        // A snap without a usable address keeps an empty one (shown as unavailable).
        let odd = decode_feed(&feed_bytes(FRIEND, "f", &[snap_bytes("s", 1, 0, "http://plain")], 5)).unwrap();
        assert!(odd[0].snaps[0].media_url.is_empty());
        assert!(decode_feed(&[0x0a, 0x05, 1]).is_err());
    }

    #[test]
    fn reads_the_view_history() {
        let mut owner = Vec::new();
        put_halves(&mut owner, 4, FRIEND).unwrap();
        let mut h = Vec::new();
        put_bytes(&mut h, 1, b"snap-a");
        h.extend(owner);
        put_num(&mut h, 5, 3_000);
        put_num(&mut h, 6, 1);
        put_num(&mut h, 7, 1_500);
        let mut top = Vec::new();
        put_bytes(&mut top, 1, b"dweb-1");
        put_bytes(&mut top, 2, &h);
        assert_eq!(decode_view_history(&top).unwrap(), vec![("snap-a".to_string(), 1_500)]);
    }
}
