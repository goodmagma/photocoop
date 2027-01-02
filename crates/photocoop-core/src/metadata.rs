//! What a photo or a video says about itself: EXIF for photos (JPEG, HEIC, PNG, WebP…),
//! container metadata for videos (MP4, MOV). Read with `nom-exif`, in pure Rust.

use std::io::Read;
use std::path::Path;

use nom_exif::{EntryValue, Exif, ExifDateTime, ExifTag, GPSInfo, MediaKind, MediaParser, MediaSource};
use nom_exif::{TrackInfo, TrackInfoTag};

use crate::datetime::DateTime;

/// The metadata PhotoCoop keeps. Every field is optional: many files lack some of them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Metadata {
    /// When the photo was taken, from EXIF: the camera's wall clock and, when the camera
    /// wrote it, the offset from UTC in seconds.
    pub exif_taken: Option<(DateTime, Option<i32>)>,
    /// When the photo was last changed, from EXIF, if that is the only date it has. It may be
    /// the day of the shot or, years later, that of an edit.
    pub exif_changed: Option<(DateTime, Option<i32>)>,
    /// When the video was recorded, from its container: Unix seconds (UTC).
    pub video_created: Option<i64>,
    /// Latitude and longitude in decimal degrees.
    pub location: Option<(f64, f64)>,
    pub make: Option<String>,
    pub model: Option<String>,
    /// Size in pixels as stored, before any rotation.
    pub width: Option<u32>,
    pub height: Option<u32>,
    /// EXIF orientation, 1 to 8.
    pub orientation: Option<u16>,
    pub duration_ms: Option<u64>,
}

/// Reads the metadata of the file at `path`. Fails for formats `nom-exif` does not know and
/// for photos without EXIF.
pub fn read(path: &Path) -> Result<Metadata, String> {
    parse(MediaSource::open(path).map_err(|e| e.to_string())?)
}

/// Like [`read`], for a whole file already in memory (a photo read from a phone).
pub fn read_bytes(bytes: Vec<u8>) -> Result<Metadata, String> {
    parse(MediaSource::from_memory(bytes).map_err(|e| e.to_string())?)
}

fn parse<R: Read>(source: MediaSource<R>) -> Result<Metadata, String> {
    let mut parser = MediaParser::new();
    match source.kind() {
        MediaKind::Image => {
            let exif: Exif = parser.parse_exif(source).map_err(|e| e.to_string())?.into();
            Ok(from_exif(&exif))
        }
        MediaKind::Track => {
            let track = parser.parse_track(source).map_err(|e| e.to_string())?;
            Ok(from_track(&track))
        }
    }
}

fn from_exif(exif: &Exif) -> Metadata {
    let date = |tag| exif.get(tag)?.as_datetime().map(wall_clock).filter(|(t, _)| t.is_plausible());
    let taken = date(ExifTag::DateTimeOriginal).or_else(|| date(ExifTag::CreateDate));
    Metadata {
        exif_taken: taken,
        exif_changed: if taken.is_none() { date(ExifTag::ModifyDate) } else { None },
        video_created: None,
        location: exif.gps_info().and_then(location),
        make: text(exif.get(ExifTag::Make)),
        model: text(exif.get(ExifTag::Model)),
        width: exif.get(ExifTag::ExifImageWidth).or(exif.get(ExifTag::ImageWidth)).and_then(number),
        height: exif.get(ExifTag::ExifImageHeight).or(exif.get(ExifTag::ImageHeight)).and_then(number),
        orientation: exif.get(ExifTag::Orientation).and_then(|v| v.as_u16()).filter(|o| (1..=8).contains(o)),
        duration_ms: None,
    }
}

fn from_track(track: &TrackInfo) -> Metadata {
    let created = track.get(TrackInfoTag::CreateDate).and_then(|v| v.as_datetime()).map(|t| match t {
        ExifDateTime::Aware(t) => t.timestamp(),
        ExifDateTime::Naive(t) => t.and_utc().timestamp(),
    });
    Metadata {
        exif_taken: None,
        exif_changed: None,
        video_created: created.filter(|secs| DateTime::from_seconds(*secs).is_plausible()),
        location: track.gps_info().and_then(location),
        make: text(track.get(TrackInfoTag::Make)),
        model: text(track.get(TrackInfoTag::Model)),
        width: track.get(TrackInfoTag::Width).and_then(number),
        height: track.get(TrackInfoTag::Height).and_then(number),
        orientation: None,
        duration_ms: track.get(TrackInfoTag::DurationMs).and_then(|v| v.as_u64()),
    }
}

/// The wall-clock time of an EXIF date and its offset from UTC in seconds, if it has one.
fn wall_clock(t: ExifDateTime) -> (DateTime, Option<i32>) {
    let offset = t.aware().map(|a| a.offset().local_minus_utc());
    (DateTime::from_seconds(t.into_naive().and_utc().timestamp()), offset)
}

fn location(gps: &GPSInfo) -> Option<(f64, f64)> {
    let (lat, lon) = (gps.latitude_decimal()?, gps.longitude_decimal()?);
    // 0,0 is what some phones write when they have no fix.
    let valid = lat.is_finite() && lon.is_finite() && lat.abs() <= 90.0 && lon.abs() <= 180.0;
    (valid && (lat, lon) != (0.0, 0.0)).then_some((lat, lon))
}

fn text(value: Option<&EntryValue>) -> Option<String> {
    let s = value?.as_str()?.trim_matches(|c: char| c.is_whitespace() || c == '\0');
    (!s.is_empty()).then(|| s.to_string())
}

fn number(value: &EntryValue) -> Option<u32> {
    value.as_u32().or_else(|| value.as_u16().map(u32::from)).filter(|n| *n > 0)
}

/// Minimal media files built byte by byte, so tests need no sample photos.
#[cfg(test)]
pub(crate) mod samples {
    /// One IFD entry: tag, TIFF type, count, value bytes (little endian).
    type Entry = (u16, u16, u32, Vec<u8>);

    const ASCII: u16 = 2;
    const SHORT: u16 = 3;
    const LONG: u16 = 4;
    const RATIONAL: u16 = 5;

    fn ascii(tag: u16, s: &str) -> Entry {
        let mut bytes = s.as_bytes().to_vec();
        bytes.push(0);
        (tag, ASCII, bytes.len() as u32, bytes)
    }

    fn long(tag: u16, v: u32) -> Entry {
        (tag, LONG, 1, v.to_le_bytes().to_vec())
    }

    fn rationals(tag: u16, values: &[(u32, u32)]) -> Entry {
        let bytes: Vec<u8> =
            values.iter().flat_map(|(n, d)| n.to_le_bytes().into_iter().chain(d.to_le_bytes())).collect();
        (tag, RATIONAL, values.len() as u32, bytes)
    }

    fn ifd_len(entries: &[Entry]) -> usize {
        2 + 12 * entries.len()
            + 4
            + entries.iter().map(|e| if e.3.len() > 4 { e.3.len() } else { 0 }).sum::<usize>()
    }

    /// Serialises an IFD that starts at `offset` in the TIFF data.
    fn ifd(entries: &[Entry], offset: usize) -> Vec<u8> {
        let mut out = (entries.len() as u16).to_le_bytes().to_vec();
        let mut data: Vec<u8> = Vec::new();
        let data_start = offset + 2 + 12 * entries.len() + 4;
        for (tag, kind, count, value) in entries {
            out.extend(tag.to_le_bytes());
            out.extend(kind.to_le_bytes());
            out.extend(count.to_le_bytes());
            if value.len() <= 4 {
                let mut inline = value.clone();
                inline.resize(4, 0);
                out.extend(inline);
            } else {
                out.extend(((data_start + data.len()) as u32).to_le_bytes());
                data.extend(value);
            }
        }
        out.extend(0u32.to_le_bytes());
        out.extend(data);
        out
    }

    /// A JPEG whose only date is that of an edit, such as "2023:08:01 10:00:00".
    pub fn jpeg_edited(changed: &str) -> Vec<u8> {
        let mut jpeg = jpeg(ifd(&[ascii(0x0132, changed)], 8));
        // `nom-exif` does not read files smaller than 128 bytes.
        jpeg.resize(200, 0);
        jpeg
    }

    /// A JPEG holding only an EXIF segment, made of these IFDs.
    fn jpeg(ifds: Vec<u8>) -> Vec<u8> {
        let mut tiff = b"II\x2A\x00\x08\x00\x00\x00".to_vec();
        tiff.extend(ifds);
        let mut jpeg = vec![0xFF, 0xD8, 0xFF, 0xE1];
        jpeg.extend(((2 + 6 + tiff.len()) as u16).to_be_bytes());
        jpeg.extend(b"Exif\0\0");
        jpeg.extend(tiff);
        jpeg.extend([0xFF, 0xD9]);
        jpeg
    }

    /// A JPEG holding only an EXIF segment: taken on 2026-11-27 at 20:10:03, UTC+1, in Rome.
    pub fn jpeg_with_exif() -> Vec<u8> {
        let mut exif_ifd = vec![
            ascii(0x9003, "2026:11:27 20:10:03"),
            ascii(0x9011, "+01:00"),
            long(0xA002, 4000),
            long(0xA003, 3000),
        ];
        exif_ifd.sort_by_key(|e| e.0);
        let gps_ifd = vec![
            ascii(0x0001, "N"),
            rationals(0x0002, &[(41, 1), (53, 1), (2400, 100)]),
            ascii(0x0003, "E"),
            rationals(0x0004, &[(12, 1), (29, 1), (2400, 100)]),
        ];
        let make_model = [ascii(0x010F, "Xiaomi"), ascii(0x0110, "POCO X6 Pro 5G")];
        let orientation: Entry = (0x0112, SHORT, 1, 6u16.to_le_bytes().to_vec());
        // IFD0 holds pointers to the other two, so its size does not depend on their offsets.
        let ifd0_len = ifd_len(&[
            make_model[0].clone(),
            make_model[1].clone(),
            orientation.clone(),
            long(0x8769, 0),
            long(0x8825, 0),
        ]);
        let exif_at = 8 + ifd0_len;
        let gps_at = exif_at + ifd_len(&exif_ifd);
        let ifd0 = vec![
            make_model[0].clone(),
            make_model[1].clone(),
            orientation,
            long(0x8769, exif_at as u32),
            long(0x8825, gps_at as u32),
        ];
        jpeg([ifd(&ifd0, 8), ifd(&exif_ifd, exif_at), ifd(&gps_ifd, gps_at)].concat())
    }

    /// The same photo with an XMP segment before the EXIF one, as some editors leave it.
    pub fn jpeg_with_xmp_first() -> Vec<u8> {
        let xmp = b"http://ns.adobe.com/xap/1.0/\0<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"></x:xmpmeta>";
        let mut jpeg = vec![0xFF, 0xD8, 0xFF, 0xE1];
        jpeg.extend(((2 + xmp.len()) as u16).to_be_bytes());
        jpeg.extend(xmp);
        jpeg.extend(&jpeg_with_exif()[2..]);
        jpeg
    }

    fn mp4_box(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut out = ((8 + body.len()) as u32).to_be_bytes().to_vec();
        out.extend(kind);
        out.extend(body);
        out
    }

    /// An MP4 with only a movie header: recorded on 2026-11-27 at 19:10:03 UTC, 5 s long.
    pub fn mp4_with_creation_time() -> Vec<u8> {
        mp4(false)
    }

    /// The same video, with the times of its header in 64 bits.
    pub fn mp4_with_long_times() -> Vec<u8> {
        mp4(true)
    }

    fn mp4(long_times: bool) -> Vec<u8> {
        const SINCE_1904: u32 = 2_082_844_800;
        let created = 1_795_806_603u32.wrapping_add(SINCE_1904);
        let time =
            |v: u32| if long_times { u64::from(v).to_be_bytes().to_vec() } else { v.to_be_bytes().to_vec() };
        let mut mvhd = vec![u8::from(long_times), 0, 0, 0];
        mvhd.extend(time(created));
        mvhd.extend(time(created));
        mvhd.extend(1000u32.to_be_bytes());
        mvhd.extend(time(5000));
        mvhd.extend(0x0001_0000u32.to_be_bytes());
        mvhd.extend(0x0100u16.to_be_bytes());
        mvhd.extend([0u8; 10]);
        for v in [0x0001_0000u32, 0, 0, 0, 0x0001_0000, 0, 0, 0, 0x4000_0000] {
            mvhd.extend(v.to_be_bytes());
        }
        mvhd.extend([0u8; 24]);
        mvhd.extend(2u32.to_be_bytes());
        let mut file = mp4_box(b"ftyp", b"isom\x00\x00\x02\x00isomiso2mp41");
        file.extend(mp4_box(b"moov", &mp4_box(b"mvhd", &mvhd)));
        file.extend(mp4_box(b"mdat", &[0u8; 16]));
        file
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_exif_from_a_jpeg() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("IMG_1.jpg");
        std::fs::write(&path, samples::jpeg_with_exif()).unwrap();
        let meta = read(&path).unwrap();
        assert_eq!(read_bytes(samples::jpeg_with_exif()).unwrap(), meta);
        assert_eq!(meta.exif_taken, Some((DateTime::new(2026, 11, 27, 20, 10, 3).unwrap(), Some(3600))));
        assert_eq!(meta.make.as_deref(), Some("Xiaomi"));
        assert_eq!(meta.model.as_deref(), Some("POCO X6 Pro 5G"));
        assert_eq!((meta.width, meta.height), (Some(4000), Some(3000)));
        assert_eq!(meta.orientation, Some(6));
        let (lat, lon) = meta.location.unwrap();
        assert!((lat - 41.89).abs() < 1e-6 && (lon - 12.49).abs() < 1e-6, "{lat} {lon}");
        assert_eq!((meta.exif_changed, meta.video_created), (None, None));
        // What comes before the EXIF does not hide it.
        assert_eq!(read_bytes(samples::jpeg_with_xmp_first()).unwrap(), meta);
    }

    #[test]
    fn the_date_of_an_edit_is_not_that_of_the_shot() {
        let meta = read_bytes(samples::jpeg_edited("2023:08:01 10:00:00")).unwrap();
        assert_eq!(meta.exif_taken, None);
        assert_eq!(meta.exif_changed, Some((DateTime::new(2023, 8, 1, 10, 0, 0).unwrap(), None)));
    }

    #[test]
    fn reads_the_creation_time_of_a_video() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("VID_1.mp4");
        std::fs::write(&path, samples::mp4_with_creation_time()).unwrap();
        let meta = read(&path).unwrap();
        assert_eq!(meta.video_created, Some(1_795_806_603));
        assert_eq!(meta.duration_ms, Some(5000));
        assert_eq!(meta.exif_taken, None);
        assert_eq!(read_bytes(samples::mp4_with_long_times()).unwrap(), meta);
    }

    #[test]
    fn files_without_metadata_fail() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("notes.jpg");
        std::fs::write(&path, b"not a photo at all").unwrap();
        assert!(read(&path).is_err());
    }
}
