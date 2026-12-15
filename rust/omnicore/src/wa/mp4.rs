//! Videos sent with their index ("moov") at the end of the file, as some cameras and editors
//! write them: WhatsApp's apps play a video while it downloads and need the index first, so
//! such a video showed as broken or only played once fully downloaded. The index is moved
//! before the media data ("faststart") and the chunk offsets it holds are moved with it; the
//! media data itself is not touched (no re-encoding, no ffmpeg).

/// One box of the file: its type and where it sits (header included).
struct Mp4Box {
    kind: [u8; 4],
    start: usize,
    end: usize,
    header: usize,
}

/// The boxes laid one after another in `data[from..to]` (None: not an MP4 that reads cleanly).
fn boxes(data: &[u8], from: usize, to: usize) -> Option<Vec<Mp4Box>> {
    let mut out = vec![];
    let mut at = from;
    while at < to {
        if to - at < 8 {
            return None;
        }
        let size32 = u32::from_be_bytes(data[at..at + 4].try_into().ok()?) as usize;
        let kind: [u8; 4] = data[at + 4..at + 8].try_into().ok()?;
        let (size, header) = match size32 {
            // The box runs to the end of its parent.
            0 => (to - at, 8),
            // A 64-bit size follows the type.
            1 => {
                if to - at < 16 {
                    return None;
                }
                (usize::try_from(u64::from_be_bytes(data[at + 8..at + 16].try_into().ok()?)).ok()?, 16)
            }
            n => (n, 8),
        };
        if size < header || at.checked_add(size)? > to {
            return None;
        }
        out.push(Mp4Box { kind, start: at, end: at + size, header });
        at += size;
    }
    Some(out)
}

/// The file with its index first, when it was after the media data (None: already first,
/// not an MP4, or one this can't rewrite safely: it is then sent as it is).
pub(super) fn faststart(data: &[u8]) -> Option<Vec<u8>> {
    let top = boxes(data, 0, data.len())?;
    if top.first().map(|b| &b.kind) != Some(b"ftyp") {
        return None;
    }
    // A fragmented MP4 has an index per fragment: nothing to move.
    if top.iter().any(|b| &b.kind == b"moof") {
        return None;
    }
    let moov = top.iter().position(|b| &b.kind == b"moov")?;
    let mdat = top.iter().position(|b| &b.kind == b"mdat")?;
    if moov < mdat {
        return None;
    }
    let (first_data, moov_start, moov_end) = (top[mdat].start, top[moov].start, top[moov].end);
    let shift = (moov_end - moov_start) as u64;
    let mut index = data[moov_start..moov_end].to_vec();
    // Data that was between the first media data and the index moves down by the index's size;
    // what was after the index stays where it was.
    let moved = |offset: u64| -> Option<u64> {
        let o = usize::try_from(offset).ok()?;
        if o >= first_data && o < moov_start { offset.checked_add(shift) } else { Some(offset) }
    };
    patch_offsets(&mut index, 0, moov_end - moov_start, &moved)?;
    let mut out = Vec::with_capacity(data.len());
    out.extend_from_slice(&data[..first_data]);
    out.extend_from_slice(&index);
    out.extend_from_slice(&data[first_data..moov_start]);
    out.extend_from_slice(&data[moov_end..]);
    Some(out)
}

/// Rewrites the chunk offsets ("stco", "co64") found in the boxes of `data[from..to]`.
fn patch_offsets(data: &mut [u8], from: usize, to: usize, moved: &dyn Fn(u64) -> Option<u64>) -> Option<()> {
    for b in boxes(data, from, to)? {
        let body = b.start + b.header;
        match &b.kind {
            // The containers on the way to the sample tables.
            b"moov" | b"trak" | b"mdia" | b"minf" | b"stbl" | b"edts" => patch_offsets(data, body, b.end, moved)?,
            b"stco" | b"co64" => {
                let wide = &b.kind == b"co64";
                let width = if wide { 8 } else { 4 };
                // Version and flags, then the number of entries.
                if b.end - body < 8 {
                    return None;
                }
                let count = u32::from_be_bytes(data[body + 4..body + 8].try_into().ok()?) as usize;
                let first = body + 8;
                if count.checked_mul(width)? > b.end - first {
                    return None;
                }
                for i in 0..count {
                    let at = first + i * width;
                    if wide {
                        let v = moved(u64::from_be_bytes(data[at..at + 8].try_into().ok()?))?;
                        data[at..at + 8].copy_from_slice(&v.to_be_bytes());
                    } else {
                        // A 32-bit offset pushed past 4 GB would need a wider table: sent as it is.
                        let v = u32::try_from(moved(u32::from_be_bytes(data[at..at + 4].try_into().ok()?) as u64)?).ok()?;
                        data[at..at + 4].copy_from_slice(&v.to_be_bytes());
                    }
                }
            }
            _ => {}
        }
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut v = ((body.len() + 8) as u32).to_be_bytes().to_vec();
        v.extend_from_slice(kind);
        v.extend_from_slice(body);
        v
    }

    fn table(kind: &[u8; 4], offsets: &[u64]) -> Vec<u8> {
        let mut body = vec![0, 0, 0, 0];
        body.extend_from_slice(&(offsets.len() as u32).to_be_bytes());
        for o in offsets {
            if kind == b"co64" { body.extend_from_slice(&o.to_be_bytes()) } else { body.extend_from_slice(&(*o as u32).to_be_bytes()) }
        }
        mk(kind, &body)
    }

    fn moov(stco: &[u8]) -> Vec<u8> {
        let stbl = mk(b"stbl", stco);
        let minf = mk(b"minf", &stbl);
        let mdia = mk(b"mdia", &[mk(b"mdhd", &[0; 24]), minf].concat());
        let trak = mk(b"trak", &[mk(b"tkhd", &[0; 84]), mdia].concat());
        mk(b"moov", &[mk(b"mvhd", &[0; 100]), trak].concat())
    }

    /// The chunks a file's index points to (each 4 bytes long here).
    fn chunks(file: &[u8]) -> Vec<Vec<u8>> {
        let top = boxes(file, 0, file.len()).unwrap();
        let m = top.iter().find(|b| &b.kind == b"moov").unwrap();
        let mut found = vec![];
        let mut find = |data: &[u8]| {
            for k in [b"stco", b"co64"] {
                if let Some(p) = data.windows(4).position(|w| w == k) {
                    let wide = k == b"co64";
                    let count = u32::from_be_bytes(data[p + 8..p + 12].try_into().unwrap()) as usize;
                    for i in 0..count {
                        let o = if wide {
                            u64::from_be_bytes(data[p + 12 + i * 8..p + 20 + i * 8].try_into().unwrap()) as usize
                        } else {
                            u32::from_be_bytes(data[p + 12 + i * 4..p + 16 + i * 4].try_into().unwrap()) as usize
                        };
                        found.push(file[o..o + 4].to_vec());
                    }
                }
            }
        };
        find(&file[m.start..m.end]);
        found
    }

    #[test]
    fn index_moves_before_the_data_and_still_points_to_it() {
        for kind in [b"stco", b"co64"] {
            let ftyp = mk(b"ftyp", b"isom\0\0\x02\0isomiso2mp41");
            let free = mk(b"free", &[]);
            let mdat = mk(b"mdat", b"AAAABBBBCCCC");
            let first = ftyp.len() + free.len() + 8;
            let index = moov(&table(kind, &[first as u64, first as u64 + 8]));
            let file = [ftyp.clone(), free.clone(), mdat.clone(), index.clone()].concat();
            assert_eq!(chunks(&file), vec![b"AAAA".to_vec(), b"CCCC".to_vec()]);
            let fixed = faststart(&file).expect("index moved");
            assert_eq!(fixed.len(), file.len());
            let order: Vec<[u8; 4]> = boxes(&fixed, 0, fixed.len()).unwrap().iter().map(|b| b.kind).collect();
            assert_eq!(order, vec![*b"ftyp", *b"free", *b"moov", *b"mdat"]);
            assert_eq!(chunks(&fixed), vec![b"AAAA".to_vec(), b"CCCC".to_vec()]);
            // Already first: left alone.
            assert!(faststart(&fixed).is_none());
        }
    }

    #[test]
    fn other_files_are_sent_as_they_are() {
        let ftyp = mk(b"ftyp", b"isom\0\0\x02\0");
        let mdat = mk(b"mdat", b"AAAA");
        // Fragmented: an index per fragment.
        let frag = [ftyp.clone(), mk(b"moov", &mk(b"mvex", &[])), mk(b"moof", &[]), mdat.clone()].concat();
        assert!(faststart(&frag).is_none());
        // Not an MP4, or cut short.
        assert!(faststart(b"\x1aE\xdf\xa3 webm").is_none());
        let index = moov(&table(b"stco", &[ftyp.len() as u64 + 8]));
        let file = [ftyp.clone(), mdat.clone(), index].concat();
        assert!(faststart(&file[..file.len() - 3]).is_none());
        // A table claiming more entries than it holds.
        let mut bad = [ftyp, mdat, moov(&table(b"stco", &[16]))].concat();
        let p = bad.windows(4).position(|w| w == b"stco").unwrap();
        bad[p + 8..p + 12].copy_from_slice(&1000u32.to_be_bytes());
        assert!(faststart(&bad).is_none());
    }
}
