//! A voice note as Slack's own client records one: Opus in WebM. The computer records
//! Ogg/Opus: its packets are put in WebM as they are, the sound isn't encoded again.

/// The packets of an Ogg file's first stream.
fn packets(ogg: &[u8]) -> Option<Vec<Vec<u8>>> {
    let (mut out, mut cur) = (vec![], vec![]);
    let mut rest = ogg;
    while !rest.is_empty() {
        let head = rest.get(..27).filter(|h| h.starts_with(b"OggS"))?;
        let count = head[26] as usize;
        let sizes = rest.get(27..27 + count)?;
        let mut at = 27 + count;
        for n in sizes {
            cur.extend_from_slice(rest.get(at..at + *n as usize)?);
            at += *n as usize;
            // A piece shorter than 255 ends its packet.
            if *n < 255 {
                out.push(std::mem::take(&mut cur));
            }
        }
        rest = &rest[at..];
    }
    Some(out)
}

/// How long an Opus packet lasts, in samples at 48 kHz (RFC 6716, 3.1).
fn samples(packet: &[u8]) -> u64 {
    let Some(toc) = packet.first() else { return 0 };
    let config = (toc >> 3) as usize;
    let frame = match config {
        0..12 => [480, 960, 1920, 2880][config & 3],
        12..16 => [480, 960][config & 1],
        _ => [120, 240, 480, 960][config & 3],
    };
    let frames = match toc & 3 {
        0 => 1,
        3 => packet.get(1).map_or(0, |b| b & 0x3f) as u64,
        _ => 2,
    };
    frame * frames
}

/// An EBML element: its ID, its size on eight bytes, its data.
fn element(id: &[u8], data: &[u8]) -> Vec<u8> {
    let mut out = id.to_vec();
    out.extend(((1u64 << 56) | data.len() as u64).to_be_bytes());
    out.extend_from_slice(data);
    out
}

fn number(id: &[u8], n: u64) -> Vec<u8> {
    element(id, &n.to_be_bytes())
}

/// How long a cluster lasts at most, in milliseconds (its blocks' times are 16-bit).
const CLUSTER_MS: u64 = 5_000;

/// An Ogg/Opus file as WebM; None when it isn't one.
pub fn webm(ogg: &[u8]) -> Option<Vec<u8>> {
    let all = packets(ogg)?;
    let head = all.first().filter(|h| h.starts_with(b"OpusHead") && h.len() >= 19)?;
    let channels = head[9] as u64;
    let skip = u16::from_le_bytes([head[10], head[11]]) as u64;
    let mut clusters: Vec<u8> = vec![];
    let mut blocks: Vec<u8> = vec![];
    let (mut done, mut start) = (0u64, 0u64);
    let close = |clusters: &mut Vec<u8>, blocks: &mut Vec<u8>, start: u64| {
        if !blocks.is_empty() {
            let mut data = number(&[0xE7], start);
            data.append(blocks);
            clusters.extend(element(&[0x1F, 0x43, 0xB6, 0x75], &data));
        }
    };
    for p in all.iter().skip(2).filter(|p| !p.is_empty()) {
        let at = done / 48;
        if at - start >= CLUSTER_MS {
            close(&mut clusters, &mut blocks, start);
            start = at;
        }
        // Track 1, the time since the cluster's, a key frame.
        let mut block = vec![0x81];
        block.extend(((at - start) as i16).to_be_bytes());
        block.push(0x80);
        block.extend_from_slice(p);
        blocks.extend(element(&[0xA3], &block));
        done += samples(p);
    }
    close(&mut clusters, &mut blocks, start);
    if clusters.is_empty() {
        return None;
    }
    let ebml = [number(&[0x42, 0x86], 1), number(&[0x42, 0xF7], 1), number(&[0x42, 0xF2], 4), number(&[0x42, 0xF3], 8), element(&[0x42, 0x82], b"webm"), number(&[0x42, 0x87], 4), number(&[0x42, 0x85], 2)].concat();
    let info = [
        number(&[0x2A, 0xD7, 0xB1], 1_000_000),
        element(&[0x44, 0x89], &((done.saturating_sub(skip)) as f64 / 48.0).to_be_bytes()),
        element(&[0x4D, 0x80], b"Mosaik"),
        element(&[0x57, 0x41], b"Mosaik"),
    ]
    .concat();
    let audio = [element(&[0xB5], &48_000f64.to_be_bytes()), number(&[0x9F], channels)].concat();
    let track = [
        number(&[0xD7], 1),
        number(&[0x73, 0xC5], 1),
        number(&[0x83], 2),
        element(&[0x86], b"A_OPUS"),
        element(&[0x63, 0xA2], head),
        // The encoder's delay and how much is decoded before a jump, in nanoseconds.
        number(&[0x56, 0xAA], skip * 1_000_000_000 / 48_000),
        number(&[0x56, 0xBB], 80_000_000),
        element(&[0xE1], &audio),
    ]
    .concat();
    let segment = [element(&[0x15, 0x49, 0xA9, 0x66], &info), element(&[0x16, 0x54, 0xAE, 0x6B], &element(&[0xAE], &track)), clusters].concat();
    Some([element(&[0x1A, 0x45, 0xDF, 0xA3], &ebml), element(&[0x18, 0x53, 0x80, 0x67], &segment)].concat())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A page of whole packets.
    fn page(packets: &[&[u8]]) -> Vec<u8> {
        let mut sizes = vec![];
        for p in packets {
            sizes.extend(std::iter::repeat_n(255u8, p.len() / 255));
            sizes.push((p.len() % 255) as u8);
        }
        let mut out = b"OggS".to_vec();
        out.extend([0u8; 22]);
        out.push(sizes.len() as u8);
        out.extend(sizes);
        packets.iter().for_each(|p| out.extend_from_slice(p));
        out
    }

    #[test]
    fn an_opus_recording_goes_as_webm() {
        let mut head = b"OpusHead\x01\x01".to_vec();
        head.extend(312u16.to_le_bytes());
        head.extend(48_000u32.to_le_bytes());
        head.extend([0, 0, 0]);
        // 20 ms of sound a packet (config 11 is 60 ms, 31 is 20 ms), one longer than a piece.
        let long = [vec![31 << 3], vec![7u8; 300]].concat();
        let ogg = [page(&[&head]), page(&[b"OpusTags"]), page(&[&long, &[31 << 3, 1, 2]])].concat();
        let out = webm(&ogg).unwrap();
        assert!(out.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]));
        let has = |b: &[u8]| out.windows(b.len()).any(|w| w == b);
        assert!(has(b"A_OPUS") && has(&head) && has(&long));
        assert!(has(&[0x81, 0, 20, 0x80, 31 << 3, 1, 2]), "the second packet starts at 20 ms");
        assert_eq!((samples(&[11 << 3]), samples(&[(31 << 3) | 1]), samples(&[(31 << 3) | 3, 3])), (2880, 1920, 2880));
        assert!(webm(b"not a sound").is_none() && webm(&page(&[b"vorbis"])).is_none() && webm(&ogg[..40]).is_none());
    }
}
