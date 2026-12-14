//! The first picture of a video and its details, reading only a few pieces of the file: the
//! index (`moov`, at the start or at the end of an MP4 or MOV) and the first frame. Made for
//! phones, where reading a whole video takes seconds.
//!
//! The frame is not decoded here. It comes back as a video of its own, one frame long, that the
//! system can make a thumbnail of as of any other video.

use std::io;

/// Bytes read at a time while looking for the index: enough for the whole index of a short
/// video.
const WINDOW: usize = 64 * 1024;
/// An index larger than this is not read: hours of video have a few MB.
const MAX_INDEX: u64 = 32 << 20;
/// A frame larger than this is not read.
const MAX_FRAME: usize = 16 << 20;
/// Boxes looked at before giving up on finding the index.
const MAX_BOXES: usize = 64;

/// Reads up to `len` bytes from `offset`; fewer only at the end of the file.
pub type ReadAt<'a> = dyn FnMut(u64, usize) -> io::Result<Vec<u8>> + 'a;

/// What was read of a video.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VideoStart {
    /// The file type and the index, with no frames: [`crate::metadata::read_bytes`] reads the
    /// date, the place and the duration from it.
    pub index: Vec<u8>,
    /// A video holding only the first frame, turned like the original. `None` when the index
    /// does not say where the frame is, or the first frame needs others to be shown.
    pub clip: Option<Vec<u8>>,
}

/// Reads the start of a video of `size` bytes. `None` when it is not an MP4 or MOV file, or it
/// has no index (a recording that was cut off).
pub fn read(size: u64, read_at: &mut ReadAt<'_>) -> io::Result<Option<VideoStart>> {
    let Some((file_type, moov)) = find_index(size, read_at)? else { return Ok(None) };
    let clip = match first_frame(&moov).filter(|f| f.offset.saturating_add(f.len as u64) <= size) {
        Some(frame) => {
            let data = read_at(frame.offset, frame.len)?;
            if data.len() == frame.len { one_frame(&file_type, &moov, &data) } else { None }
        }
        None => None,
    };
    Ok(Some(VideoStart { index: [file_type, moov].concat(), clip }))
}

/// Reads only what [`VideoStart::index`] holds, for the details without the picture.
pub fn read_index(size: u64, read_at: &mut ReadAt<'_>) -> io::Result<Option<Vec<u8>>> {
    Ok(find_index(size, read_at)?.map(|(file_type, moov)| [file_type, moov].concat()))
}

/// The `ftyp` and `moov` boxes, whole.
fn find_index(size: u64, read_at: &mut ReadAt<'_>) -> io::Result<Option<(Vec<u8>, Vec<u8>)>> {
    let mut file_type = None;
    let (mut window, mut window_at) = (Vec::new(), 0u64);
    let mut at = 0u64;
    for _ in 0..MAX_BOXES {
        if at >= size {
            return Ok(None);
        }
        // The header of a box is at most 16 bytes.
        let inside = (at - window_at) as usize;
        if window.is_empty() || (inside + 16 > window.len() && window_at + (window.len() as u64) < size) {
            (window, window_at) = (read_at(at, WINDOW)?, at);
        }
        let rest = window.get((at - window_at) as usize..).unwrap_or_default();
        let Some(header) = header(rest, size - at) else { return Ok(None) };
        let wanted = match &header.kind {
            b"ftyp" if at == 0 => WINDOW as u64,
            b"moov" => MAX_INDEX,
            // Old QuickTime files start with one of these instead.
            b"mdat" | b"wide" | b"free" | b"skip" if at == 0 => 0,
            _ if at == 0 => return Ok(None),
            _ => 0,
        };
        if wanted > 0 {
            if header.size > wanted {
                return Ok(None);
            }
            let len = header.size as usize;
            let whole = match rest.get(..len) {
                Some(whole) => whole.to_vec(),
                None => {
                    let have = rest.len();
                    let mut whole = rest.to_vec();
                    whole.extend(read_at(at + have as u64, len - have)?);
                    whole
                }
            };
            if whole.len() != len {
                return Ok(None);
            }
            if header.kind == *b"moov" {
                return Ok(Some((file_type.unwrap_or_default(), whole)));
            }
            file_type = Some(whole);
        }
        at = at.saturating_add(header.size);
    }
    Ok(None)
}

struct Header {
    kind: [u8; 4],
    /// Bytes of the header itself.
    len: usize,
    /// Bytes of the whole box, header included.
    size: u64,
}

/// The header of the box at the start of `data`, with `room` bytes left in what holds it.
fn header(data: &[u8], room: u64) -> Option<Header> {
    let kind = data.get(4..8)?.try_into().ok()?;
    let (len, size) = match u32_at(data, 0)? {
        0 => (8, room),
        1 => (16, u64_at(data, 8)?),
        size => (8, u64::from(size)),
    };
    (size >= len as u64 && size <= room).then_some(Header { kind, len, size })
}

/// The boxes inside `data`: their kind, their content and the whole of them.
fn boxes(mut data: &[u8]) -> impl Iterator<Item = ([u8; 4], &[u8], &[u8])> {
    std::iter::from_fn(move || {
        let header = header(data, data.len() as u64)?;
        let (whole, rest) = data.split_at_checked(header.size as usize)?;
        data = rest;
        Some((header.kind, &whole[header.len..], whole))
    })
}

fn child<'a>(data: &'a [u8], kind: &[u8; 4]) -> Option<&'a [u8]> {
    boxes(data).find(|(k, ..)| k == kind).map(|(_, body, _)| body)
}

fn path<'a>(data: &'a [u8], kinds: &[&[u8; 4]]) -> Option<&'a [u8]> {
    kinds.iter().try_fold(data, |data, kind| child(data, kind))
}

fn u32_at(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(data.get(at..at.checked_add(4)?)?.try_into().ok()?))
}

fn u64_at(data: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_be_bytes(data.get(at..at.checked_add(8)?)?.try_into().ok()?))
}

/// The content of the first video track.
fn video_track(moov: &[u8]) -> Option<&[u8]> {
    let is_video = |track: &&[u8]| {
        path(track, &[b"mdia", b"hdlr"]).and_then(|hdlr| hdlr.get(8..12)).is_some_and(|kind| kind == b"vide")
    };
    boxes(child(moov, b"moov")?).filter(|(k, ..)| k == b"trak").map(|(_, body, _)| body).find(is_video)
}

struct Frame {
    offset: u64,
    len: usize,
}

/// Where the first frame of the video is.
fn first_frame(moov: &[u8]) -> Option<Frame> {
    let table = path(video_track(moov)?, &[b"mdia", b"minf", b"stbl"])?;
    // The frames that can be shown on their own; all of them when there is no list.
    if let Some(alone) = child(table, b"stss")
        && u32_at(alone, 8) != Some(1)
    {
        return None;
    }
    let sizes = child(table, b"stsz")?;
    let len = match u32_at(sizes, 4)? {
        0 => u32_at(sizes, 12)?,
        all => all,
    } as usize;
    let offset = match child(table, b"stco") {
        Some(chunks) => u64::from(u32_at(chunks, 8)?),
        None => u64_at(child(table, b"co64")?, 8)?,
    };
    (len > 0 && len <= MAX_FRAME).then_some(Frame { offset, len })
}

/// A video holding only `frame`, the first one of the video described by `moov`.
fn one_frame(file_type: &[u8], moov: &[u8], frame: &[u8]) -> Option<Vec<u8>> {
    let track = video_track(moov)?;
    let media = child(track, b"mdia")?;
    let info = child(media, b"minf")?;
    let description = boxes(child(info, b"stbl")?).find(|(k, ..)| k == b"stsd")?.2;
    let movie_header = child(child(moov, b"moov")?, b"mvhd")?;
    let media_header = child(media, b"mdhd")?;
    let movie_second = timescale(movie_header)?;
    let media_second = timescale(media_header)?;

    // One frame, shown for a second. Its place in the file is known once the rest is made:
    // what depends on it has a fixed size.
    let build = |offset: u32| -> Option<Vec<u8>> {
        let table = make(
            b"stbl",
            &[
                description,
                &make(b"stts", &[&words(&[0, 1, 1, media_second])]),
                &make(b"stsc", &[&words(&[0, 1, 1, 1, 1])]),
                &make(b"stsz", &[&words(&[0, 0, 1, frame.len() as u32])]),
                &make(b"stco", &[&words(&[0, 1, offset])]),
            ],
        );
        let info = with(info, &[(b"stbl", &table)]);
        let header = make(b"mdhd", &[&lasting(media_header, 12, 20, media_second)?]);
        let media = with(media, &[(b"mdhd", &header), (b"minf", &make(b"minf", &[&info]))]);
        // The rotation is in the header of the track: it is kept.
        let header = make(b"tkhd", &[&lasting(child(track, b"tkhd")?, 16, 24, movie_second)?]);
        let track = make(b"trak", &[&header, &make(b"mdia", &[&media])]);
        let header = make(b"mvhd", &[&lasting(movie_header, 12, 20, movie_second)?]);
        Some([file_type, &make(b"moov", &[&header, &track])].concat())
    };
    let start = build(0)?.len() as u32;
    let mut out = build(start.checked_add(8)?)?;
    out.extend(make(b"mdat", &[frame]));
    Some(out)
}

/// A box of `kind` holding `parts` one after the other.
fn make(kind: &[u8; 4], parts: &[&[u8]]) -> Vec<u8> {
    let len: usize = parts.iter().map(|p| p.len()).sum();
    let mut out = ((8 + len) as u32).to_be_bytes().to_vec();
    out.extend(kind);
    parts.iter().for_each(|p| out.extend(*p));
    out
}

/// The boxes of `data`, those of the kinds given replaced.
fn with(data: &[u8], replaced: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    for (kind, _, whole) in boxes(data) {
        out.extend(replaced.iter().find(|(k, _)| **k == kind).map_or(whole, |(_, new)| new));
    }
    out
}

fn words(values: &[u32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_be_bytes()).collect()
}

/// Units per second, from the header of the movie or of a track's media: both start alike, with
/// times of 4 bytes in version 0 and of 8 in version 1.
fn timescale(header: &[u8]) -> Option<u32> {
    u32_at(header, if *header.first()? == 1 { 20 } else { 12 }).filter(|t| *t > 0)
}

/// `header` with its duration changed. The duration follows 4 bytes after `version_0` or
/// `version_1`, by the version of the header.
fn lasting(header: &[u8], version_0: usize, version_1: usize, duration: u32) -> Option<Vec<u8>> {
    let mut out = header.to_vec();
    if *header.first()? == 1 {
        out.get_mut(version_1 + 4..version_1 + 12)?.copy_from_slice(&u64::from(duration).to_be_bytes());
    } else {
        out.get_mut(version_0 + 4..version_0 + 8)?.copy_from_slice(&duration.to_be_bytes());
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: &[u8] = b"the first frame";

    struct Video {
        index_first: bool,
        version: u8,
        /// Chunk offsets of 8 bytes.
        wide: bool,
        first_alone: u32,
    }

    const PLAIN: Video = Video { index_first: false, version: 0, wide: false, first_alone: 1 };

    /// A header with times of 4 or 8 bytes: timescale 1000 and a duration of 7 seconds.
    fn timed(version: u8, track: bool, tail: &[u8]) -> Vec<u8> {
        let mut out = vec![version, 0, 0, 0];
        let wide = version == 1;
        out.extend(vec![0; if wide { 16 } else { 8 }]);
        // A track has its number here, then 4 bytes unused.
        out.extend(if track { words(&[1, 0]) } else { words(&[1000]) });
        out.extend(if wide { 7000u64.to_be_bytes().to_vec() } else { words(&[7000]) });
        out.extend(tail);
        out
    }

    fn handler(kind: &[u8; 4]) -> Vec<u8> {
        make(b"hdlr", &[&words(&[0, 0]), kind, &[0; 13]])
    }

    /// An audio track, then a video track whose first frame is [`FRAME`].
    fn video(v: &Video) -> Vec<u8> {
        let build = |frame_at: u64| {
            let chunks = if v.wide {
                make(b"co64", &[&words(&[0, 2]), &frame_at.to_be_bytes(), &99u64.to_be_bytes()])
            } else {
                make(b"stco", &[&words(&[0, 2, frame_at as u32, 99])])
            };
            let table = make(
                b"stbl",
                &[
                    &make(b"stsd", &[b"codec"]),
                    &make(b"stss", &[&words(&[0, 2, v.first_alone, 30])]),
                    &make(b"stsz", &[&words(&[0, 0, 3, FRAME.len() as u32, 4, 4])]),
                    &chunks,
                ],
            );
            let info = make(b"minf", &[&make(b"vmhd", &[&[0; 12]]), &table]);
            let media =
                make(b"mdia", &[&make(b"mdhd", &[&timed(v.version, false, &[])]), &handler(b"vide"), &info]);
            let track = make(b"trak", &[&make(b"tkhd", &[&timed(v.version, true, b"turned")]), &media]);
            let audio = make(b"trak", &[&make(b"mdia", &[&handler(b"soun")])]);
            make(b"moov", &[&make(b"mvhd", &[&timed(v.version, false, b"rate")]), &audio, &track])
        };
        let file_type = make(b"ftyp", &[b"isom\0\0\0\0isom"]);
        // Longer than what is read at a time, so that the index at the end needs a second look.
        let data = make(b"mdat", &[FRAME, &vec![7; 3 * WINDOW]]);
        let at = file_type.len() + 8 + if v.index_first { build(0).len() } else { 0 };
        let moov = build(at as u64);
        if v.index_first { [file_type, moov, data].concat() } else { [file_type, data, moov].concat() }
    }

    /// Reads `file`, with the bytes read.
    fn start(file: &[u8]) -> (Option<VideoStart>, usize) {
        let mut bytes = 0;
        let found = read(file.len() as u64, &mut |at, len| {
            let rest = &file[(at as usize).min(file.len())..];
            let piece = rest[..len.min(rest.len())].to_vec();
            bytes += piece.len();
            Ok(piece)
        });
        (found.unwrap(), bytes)
    }

    #[test]
    fn a_clip_holds_the_first_frame_and_the_rotation() {
        for (index_first, version, wide) in
            [(false, 0, false), (true, 0, false), (false, 1, true), (true, 1, true)]
        {
            let file = video(&Video { index_first, version, wide, ..PLAIN });
            let (found, bytes) = start(&file);
            let found = found.unwrap();
            assert!(bytes < file.len(), "{bytes} of {}", file.len());
            assert!(found.index.windows(4).any(|w| w == b"soun"), "the index is whole");

            let clip = found.clip.unwrap();
            let moov = boxes(&clip).find(|(k, ..)| k == b"moov").unwrap().2;
            let frame = first_frame(moov).unwrap();
            assert_eq!(&clip[frame.offset as usize..][..frame.len], FRAME);
            assert_eq!(frame.offset as usize + frame.len, clip.len());
            let track = video_track(moov).unwrap();
            let header = child(track, b"tkhd").unwrap();
            assert!(header.ends_with(b"turned"));
            // Every duration is now a second.
            for header in [
                child(child(moov, b"moov").unwrap(), b"mvhd").unwrap(),
                path(track, &[b"mdia", b"mdhd"]).unwrap(),
            ] {
                let duration = if version == 1 {
                    u64_at(header, 24).unwrap()
                } else {
                    u32_at(header, 16).unwrap().into()
                };
                assert_eq!((timescale(header), duration), (Some(1000), 1000));
            }
            let duration =
                if version == 1 { u64_at(header, 28).unwrap() } else { u32_at(header, 20).unwrap().into() };
            assert_eq!(duration, 1000);
            // A clip is a video like any other.
            assert_eq!(start(&clip).0.unwrap().clip.unwrap(), clip);
        }
    }

    #[test]
    fn no_clip_when_the_first_frame_needs_others() {
        let (found, _) = start(&video(&Video { first_alone: 5, ..PLAIN }));
        assert_eq!(found.unwrap().clip, None);
    }

    #[test]
    fn the_details_come_from_the_index() {
        let (found, _) = start(&crate::metadata::samples::mp4_with_creation_time());
        let found = found.unwrap();
        assert_eq!(found.clip, None);
        let meta = crate::metadata::read_bytes(found.index).unwrap();
        assert_eq!((meta.video_created, meta.duration_ms), (Some(1_795_806_603), Some(5000)));
    }

    #[test]
    fn other_files_and_damaged_ones() {
        assert_eq!(start(b"").0, None);
        assert_eq!(start(b"not a video, only some text that is long enough").0, None);
        assert_eq!(start(&[0xFF; 100]).0, None);
        let file = video(&PLAIN);
        // Cut anywhere, or with any byte of the index changed: no panic.
        for len in [10, 30, WINDOW, file.len() - 200, file.len() - 1] {
            assert_eq!(start(&file[..len]).0, None, "{len}");
        }
        let index_first = video(&Video { index_first: true, ..PLAIN });
        for i in 0..700 {
            let mut damaged = index_first.clone();
            damaged[i] = !damaged[i];
            start(&damaged);
        }
    }

    #[test]
    fn a_read_error_comes_back() {
        let failed = read(1000, &mut |_, _| Err(io::Error::other("unplugged")));
        assert_eq!(failed.unwrap_err().to_string(), "unplugged");
    }
}
