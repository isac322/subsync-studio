use crate::model::Cue;
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::Path;

const EBML: u32 = 0x1a45dfa3;
const SEGMENT: u32 = 0x18538067;
const SEEK_HEAD: u32 = 0x114d9b74;
const INFO: u32 = 0x1549a966;
const CUES: u32 = 0x1c53bb6b;
const TAGS: u32 = 0x1254c367;
const CLUSTER: u32 = 0x1f43b675;
const VOID: u32 = 0xec;
const CRC32: u32 = 0xbf;
const METADATA_LIMIT: u64 = 128 * 1024;
const CUES_LIMIT: u64 = 4 * 1024 * 1024;
const HEADER_LIMIT: usize = 128;

/// Reads indexed starts for a Matroska TrackNumber without scanning any clusters.
pub fn starts(video: &Path, track_number: u64) -> Option<Vec<i64>> {
    let mut file = File::open(video).ok()?;
    let len = file.metadata().ok()?.len();
    indexed_starts(&mut file, len, track_number)
}

/// Reads the indexed SRT cues of a Matroska TrackNumber, touching only the blocks that hold them.
pub fn subtitles(video: &Path, track_number: u64) -> Option<Vec<Cue>> {
    let file = File::open(video).ok()?;
    let len = file.metadata().ok()?.len();
    let mut file = BufReader::new(file);
    let index = read_index(&mut file, len)?;
    cue_positions(
        &index.cues,
        track_number,
        index.segment.end - index.segment.start,
    )?
    .into_iter()
    .map(|(_, position)| subtitle(&mut file, &index, position))
    .collect()
}

fn subtitle(file: &mut (impl Read + Seek), index: &Index, position: Position) -> Option<Cue> {
    let segment = index.segment;
    let cluster = read_at(
        file,
        segment.start.checked_add(position.cluster)?,
        segment.end,
        false,
    )?;
    if cluster.id != CLUSTER {
        return None;
    }
    let time = leading_element(file, cluster, 0xe7)?;
    let time = uint(&body(file, time, 8)?)?;
    let group = read_at(
        file,
        cluster.start.checked_add(position.relative?)?,
        cluster.end,
        false,
    )?;
    if group.id != 0xa0 {
        return None;
    }
    let group = body(file, group, METADATA_LIMIT)?;
    let mut fields = group.as_slice();
    let (mut block, mut duration) = (None, None);
    while !fields.is_empty() {
        let (id, value) = next(&mut fields)?;
        match id {
            0xa1 => set(&mut block, value)?,
            0x9b => set(&mut duration, uint(value)?)?,
            _ => (),
        }
    }
    let mut block = block?;
    let (track, _) = vint(&mut block, 8, true)?;
    let (&[high, low, flags], text) = block.split_first_chunk::<3>()?;
    // Lacing packs several frames into one block, which subtitles never need.
    if track != position.track || flags & 0x06 != 0 {
        return None;
    }
    let start = time.checked_add_signed(i64::from(i16::from_be_bytes([high, low])))?;
    Some(Cue {
        start: milliseconds(start, index.scale)?,
        end: milliseconds(start.checked_add(duration?)?, index.scale)?,
        text: std::str::from_utf8(text).ok()?.replace("\r\n", "\n"),
    })
}

fn milliseconds(ticks: u64, scale: u64) -> Option<i64> {
    let ns = u128::from(ticks) * u128::from(scale);
    i64::try_from(ns.checked_add(500_000)? / 1_000_000).ok()
}

struct Index {
    segment: Element,
    scale: u64,
    cues: Vec<u8>,
}

fn indexed_starts(file: &mut (impl Read + Seek), len: u64, track: u64) -> Option<Vec<i64>> {
    let index = read_index(file, len)?;
    cue_starts(
        &index.cues,
        track,
        index.scale,
        index.segment.end - index.segment.start,
    )
}

fn read_index(file: &mut (impl Read + Seek), len: u64) -> Option<Index> {
    let segment = read_segment(file, len)?;
    segment_index(file, segment)
}

fn read_segment(file: &mut (impl Read + Seek), len: u64) -> Option<Element> {
    let mut ebml = read_at(file, 0, len, false)?;
    if ebml.id != EBML {
        return None;
    }
    let header = body(file, ebml, METADATA_LIMIT)?;
    let mut fields = header.as_slice();
    let mut doc_type = None;
    while !fields.is_empty() {
        let (id, value) = next(&mut fields)?;
        if id == 0x4282 {
            set(&mut doc_type, value)?;
        }
    }
    if !matches!(doc_type?, b"matroska" | b"webm") {
        return None;
    }
    for _ in 0..HEADER_LIMIT {
        ebml = read_at(file, ebml.end, len, true)?;
        match ebml.id {
            SEGMENT => return Some(ebml),
            VOID | CRC32 => (),
            _ => return None,
        }
    }
    None
}

fn segment_index(file: &mut (impl Read + Seek), segment: Element) -> Option<Index> {
    let mut targets = SeekTargets::default();
    if let Some(head) = leading_element(file, segment, SEEK_HEAD) {
        targets.read(&body(file, head, METADATA_LIMIT)?, segment)?;
        if let Some(position) = targets.second_head.take() {
            if position < head.end {
                return None;
            }
            let second = read_at(file, position, segment.end, false)?;
            if second.id != SEEK_HEAD {
                return None;
            }
            targets.read(&body(file, second, METADATA_LIMIT)?, segment)?;
            if targets.second_head.is_some() {
                return None;
            }
        }
    }
    let cues = match targets.cues {
        Some(position) => read_at(file, position, segment.end, false)?,
        None => leading_element(file, segment, CUES)?,
    };
    let info = match targets.info {
        Some(position) => read_at(file, position, segment.end, false)?,
        None => leading_element(file, segment, INFO)?,
    };
    if cues.id != CUES || info.id != INFO {
        return None;
    }
    Some(Index {
        segment,
        scale: timestamp_scale(&body(file, info, METADATA_LIMIT)?)?,
        cues: body(file, cues, CUES_LIMIT)?,
    })
}

#[derive(Default)]
struct SeekTargets {
    tags: Option<u64>,
    info: Option<u64>,
    cues: Option<u64>,
    second_head: Option<u64>,
}

impl SeekTargets {
    fn read(&mut self, mut entries: &[u8], segment: Element) -> Option<()> {
        while !entries.is_empty() {
            let (id, mut fields) = next(&mut entries)?;
            if id != 0x4dbb {
                continue;
            }
            let (mut target, mut offset) = (None, None);
            while !fields.is_empty() {
                let (id, value) = next(&mut fields)?;
                match id {
                    0x53ab => {
                        let mut bytes = value;
                        let id = element_id(&mut bytes)?;
                        if !bytes.is_empty() {
                            return None;
                        }
                        set(&mut target, id)?;
                    }
                    0x53ac => set(&mut offset, uint(value)?)?,
                    _ => (),
                }
            }
            let position = segment.start.checked_add(offset?)?;
            if position >= segment.end {
                return None;
            }
            match target? {
                TAGS => set(&mut self.tags, position)?,
                INFO => set(&mut self.info, position)?,
                CUES => set(&mut self.cues, position)?,
                SEEK_HEAD => set(&mut self.second_head, position)?,
                _ => (),
            }
        }
        Some(())
    }
}

/// Older mkvmerge versions write statistics but omit them from JSON identification.
/// Read the muxer's independent count, never the number of index entries.
pub fn frame_count(video: &Path, uid: u64) -> Option<usize> {
    let mut file = File::open(video).ok()?;
    let len = file.metadata().ok()?.len();
    let segment = read_segment(&mut file, len)?;
    let head = leading_element(&mut file, segment, SEEK_HEAD)?;
    let mut targets = SeekTargets::default();
    targets.read(&body(&mut file, head, METADATA_LIMIT)?, segment)?;
    let tags = read_at(&mut file, targets.tags?, segment.end, false)?;
    if tags.id != TAGS || uid == 0 {
        return None;
    }
    track_count(&body(&mut file, tags, METADATA_LIMIT)?, uid)
}

fn track_count(mut tags: &[u8], uid: u64) -> Option<usize> {
    let mut count = None;
    while !tags.is_empty() {
        let (id, mut tag) = next(&mut tags)?;
        if id != 0x7373 {
            continue;
        }
        let mut track = None;
        let mut frames = None;
        while !tag.is_empty() {
            let (id, mut fields) = next(&mut tag)?;
            match id {
                0x63c0 => {
                    while !fields.is_empty() {
                        let (field, value) = next(&mut fields)?;
                        if field == 0x63c5 {
                            set(&mut track, uint(value)?)?;
                        }
                    }
                }
                0x67c8 => {
                    let (mut name, mut text) = (None, None);
                    while !fields.is_empty() {
                        let (field, value) = next(&mut fields)?;
                        match field {
                            0x45a3 => set(&mut name, value)?,
                            0x4487 => set(&mut text, value)?,
                            _ => (),
                        }
                    }
                    if name == Some(b"NUMBER_OF_FRAMES".as_slice()) {
                        set(
                            &mut frames,
                            std::str::from_utf8(text?).ok()?.parse::<usize>().ok()?,
                        )?;
                    }
                }
                _ => (),
            }
        }
        if track == Some(uid)
            && let Some(n) = frames
        {
            set(&mut count, n)?;
        }
    }
    count
}

fn timestamp_scale(mut fields: &[u8]) -> Option<u64> {
    let mut scale = None;
    while !fields.is_empty() {
        let (id, value) = next(&mut fields)?;
        if id == 0x2ad7b1 {
            set(&mut scale, uint(value)?)?;
        }
    }
    Some(scale.unwrap_or(1_000_000)).filter(|scale| *scale != 0)
}

fn cue_starts(entries: &[u8], track: u64, scale: u64, segment_size: u64) -> Option<Vec<i64>> {
    let mut starts = cue_positions(entries, track, segment_size)?
        .into_iter()
        .map(|(time, _)| milliseconds(time, scale))
        .collect::<Option<Vec<_>>>()?;
    starts.sort_unstable();
    starts.dedup();
    Some(starts)
}

/// Lists a track's index entries in file order, or `None` if it has none.
fn cue_positions(
    mut entries: &[u8],
    track: u64,
    segment_size: u64,
) -> Option<Vec<(u64, Position)>> {
    let mut positions = Vec::new();
    while !entries.is_empty() {
        let (id, mut fields) = next(&mut entries)?;
        if id != 0xbb {
            continue;
        }
        let mut timestamp = None;
        let mut has_position = false;
        let first = positions.len();
        while !fields.is_empty() {
            let (id, value) = next(&mut fields)?;
            match id {
                0xb3 => set(&mut timestamp, uint(value)?)?,
                0xb7 => {
                    has_position = true;
                    let position = cue_position(value, segment_size)?;
                    if position.track == track {
                        positions.push((0, position));
                    }
                }
                _ => (),
            }
        }
        let timestamp = timestamp?;
        if !has_position {
            return None;
        }
        // The timestamp may follow the positions it applies to.
        for (time, _) in &mut positions[first..] {
            *time = timestamp;
        }
    }
    (!positions.is_empty()).then_some(positions)
}

#[derive(Clone, Copy)]
struct Position {
    track: u64,
    cluster: u64,
    relative: Option<u64>,
}

fn cue_position(mut fields: &[u8], segment_size: u64) -> Option<Position> {
    let (mut track, mut cluster, mut relative) = (None, None, None);
    while !fields.is_empty() {
        let (id, value) = next(&mut fields)?;
        match id {
            0xf7 => set(&mut track, uint(value)?)?,
            0xf1 => set(&mut cluster, uint(value)?)?,
            0xf0 => set(&mut relative, uint(value)?)?,
            _ => (),
        }
    }
    Some(Position {
        track: track.filter(|track| *track != 0)?,
        cluster: cluster.filter(|position| *position < segment_size)?,
        relative,
    })
}

#[derive(Clone, Copy)]
struct Element {
    id: u32,
    start: u64,
    end: u64,
}

fn leading_element(
    file: &mut (impl Read + Seek),
    segment: Element,
    target: u32,
) -> Option<Element> {
    let mut pos = segment.start;
    for _ in 0..HEADER_LIMIT {
        let element = read_at(file, pos, segment.end, false)?;
        match element.id {
            id if id == target => return Some(element),
            CLUSTER => return None,
            _ => pos = element.end,
        }
    }
    None
}

fn read_at(
    file: &mut (impl Read + Seek),
    pos: u64,
    limit: u64,
    allow_unknown_segment: bool,
) -> Option<Element> {
    let mut bytes = file.take(limit.checked_sub(pos)?);
    bytes.get_mut().seek(SeekFrom::Start(pos)).ok()?;
    let id = element_id(&mut bytes)?;
    let (size, width) = vint(&mut bytes, 8, true)?;
    let start = limit - bytes.limit();
    let end = if size == unknown_size(width) {
        if !allow_unknown_segment || id != SEGMENT {
            return None;
        }
        limit
    } else {
        start.checked_add(size)?
    };
    (end <= limit).then_some(Element { id, start, end })
}

fn body(file: &mut (impl Read + Seek), element: Element, max_size: u64) -> Option<Vec<u8>> {
    let size = element.end - element.start;
    if size > max_size {
        return None;
    }
    let mut result = vec![0; usize::try_from(size).ok()?];
    file.seek(SeekFrom::Start(element.start)).ok()?;
    file.read_exact(&mut result).ok()?;
    Some(result)
}

fn next<'a>(input: &mut &'a [u8]) -> Option<(u32, &'a [u8])> {
    let id = element_id(input)?;
    let (size, width) = vint(input, 8, true)?;
    if size == unknown_size(width) {
        return None;
    }
    let (value, rest) = input.split_at_checked(usize::try_from(size).ok()?)?;
    *input = rest;
    Some((id, value))
}

fn element_id(input: &mut impl Read) -> Option<u32> {
    let (id, width) = vint(input, 4, false)?;
    let data = id ^ (1 << (7 * width));
    if data == unknown_size(width) || (width > 1 && data < unknown_size(width - 1)) {
        return None;
    }
    u32::try_from(id).ok()
}

fn vint(input: &mut impl Read, max_width: usize, strip_marker: bool) -> Option<(u64, usize)> {
    let mut first = [0];
    input.read_exact(&mut first).ok()?;
    let width = first[0].leading_zeros() as usize + 1;
    if width > max_width {
        return None;
    }
    let mut bytes = [0; 8];
    bytes[8 - width] = if strip_marker {
        first[0] ^ (0x80 >> (width - 1))
    } else {
        first[0]
    };
    input.read_exact(&mut bytes[9 - width..]).ok()?;
    Some((u64::from_be_bytes(bytes), width))
}

fn unknown_size(width: usize) -> u64 {
    (1 << (7 * width)) - 1
}

fn uint(bytes: &[u8]) -> Option<u64> {
    if bytes.is_empty() || bytes.len() > 8 {
        return None;
    }
    let mut value = [0; 8];
    value[8 - bytes.len()..].copy_from_slice(bytes);
    Some(u64::from_be_bytes(value))
}

fn set<T>(slot: &mut Option<T>, value: T) -> Option<()> {
    if slot.replace(value).is_some() {
        return None;
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn elm(id: &[u8], payload: &[u8]) -> Vec<u8> {
        assert!(payload.len() < 127);
        [id, &[0x80 | payload.len() as u8], payload].concat()
    }

    fn cue(time: &[u8], track: u8) -> Vec<u8> {
        let position = elm(&[0xb7], &[0xf7, 0x81, track, 0xf1, 0x81, 0]);
        elm(&[0xbb], &[elm(&[0xb3], time), position].concat())
    }

    #[test]
    fn filters_track_and_scales_sorts_and_deduplicates() {
        let entries = [cue(&[9], 4), cue(&[3], 5), cue(&[2], 4), cue(&[9], 4)].concat();
        assert_eq!(cue_starts(&entries, 4, 500_000, 1), Some(vec![1, 5]));
        assert_eq!(cue_starts(&entries, 3, 500_000, 1), None);
    }

    #[test]
    fn follows_segment_relative_seeks_and_rejects_wrong_targets() {
        fn seek(id: u32, pos: u8) -> Vec<u8> {
            let fields = [
                elm(&[0x53, 0xab], &id.to_be_bytes()),
                elm(&[0x53, 0xac], &[pos]),
            ]
            .concat();
            elm(&[0x4d, 0xbb], &fields)
        }
        let header = elm(&EBML.to_be_bytes(), &elm(&[0x42, 0x82], b"matroska"));
        let info = elm(&INFO.to_be_bytes(), &[]);
        let cues = elm(&CUES.to_be_bytes(), &cue(&[20], 4));
        let make_head = |info_pos, cues_pos| {
            elm(
                &SEEK_HEAD.to_be_bytes(),
                &[seek(INFO, info_pos), seek(CUES, cues_pos)].concat(),
            )
        };
        let info_pos = make_head(0, 0).len() as u8;
        let cues_pos = info_pos + info.len() as u8;
        for (position, expected) in [(cues_pos, Some(vec![20])), (info_pos, None), (127, None)] {
            let contents = [make_head(info_pos, position), info.clone(), cues.clone()].concat();
            let file = [&header[..], &elm(&SEGMENT.to_be_bytes(), &contents)].concat();
            let len = file.len() as u64;
            assert_eq!(
                indexed_starts(&mut std::io::Cursor::new(&file), len, 4),
                expected
            );
            assert_eq!(
                indexed_starts(&mut std::io::Cursor::new(&file), len - 1, 4),
                None
            );
        }
    }

    #[test]
    fn reads_front_loaded_cues_without_a_seek_head() {
        let header = elm(&EBML.to_be_bytes(), &elm(&[0x42, 0x82], b"matroska"));
        let info = elm(&INFO.to_be_bytes(), &[]);
        let cues = elm(&CUES.to_be_bytes(), &cue(&[20], 4));
        let cluster = elm(&CLUSTER.to_be_bytes(), &[]);
        let contents = [&info[..], &cues, &cluster].concat();
        let file = [&header[..], &elm(&SEGMENT.to_be_bytes(), &contents)].concat();
        assert_eq!(
            indexed_starts(&mut std::io::Cursor::new(&file), file.len() as u64, 4),
            Some(vec![20])
        );
    }

    #[test]
    fn rejects_invalid_sizes_and_incomplete_cues() {
        let valid = cue(&[2], 4);
        for bad in [
            &[0][..],
            &[0xbb, 0xff],
            &[0xbb, 0x82, 0xb3, 0x81],
            &[0xbb, 0x80],
        ] {
            assert_eq!(cue_starts(&[&valid, bad].concat(), 4, 1, 1), None);
        }
        let missing_cluster = elm(&[0xbb], &[0xb3, 0x81, 2, 0xb7, 0x83, 0xf7, 0x81, 4]);
        assert_eq!(cue_starts(&missing_cluster, 4, 1, 1), None);
        assert_eq!(cue_starts(&valid, 4, 1, 0), None);
    }

    #[test]
    fn rejects_out_of_range_timestamp_and_seek_position() {
        assert_eq!(cue_starts(&cue(&[0xff; 8], 4), 4, u64::MAX, 1), None);
        let fields = [
            elm(&[0x53, 0xab], &CUES.to_be_bytes()),
            elm(&[0x53, 0xac], &[0xff; 8]),
        ]
        .concat();
        let segment = Element {
            id: SEGMENT,
            start: 10,
            end: 100,
        };
        assert_eq!(
            SeekTargets::default().read(&elm(&[0x4d, 0xbb], &fields), segment),
            None
        );
        assert_eq!(timestamp_scale(&[0x2a, 0xd7, 0xb1, 0x81, 0]), None);
    }
}
