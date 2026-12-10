//! The small preview that cameras store inside the EXIF data of a JPEG (IFD1), read without
//! decoding the photo. Phones keep the same preview and hand it out over MTP.

/// Bytes to read from the start of a JPEG to find its EXIF thumbnail: the EXIF segment is at
/// most 64 KiB and comes first, or after a short JFIF segment.
pub const HEAD_LEN: usize = 70 * 1024;

const TAG_ORIENTATION: u16 = 0x0112;
const TAG_THUMBNAIL_OFFSET: u16 = 0x0201;
const TAG_THUMBNAIL_LENGTH: u16 = 0x0202;

/// The EXIF thumbnail of a JPEG whose first bytes are `head`, as a JPEG of its own. When the
/// photo is turned (EXIF orientation 2 to 8), the thumbnail gets the same orientation in a
/// small EXIF segment, so that a browser shows it the right way up.
pub fn exif_thumbnail(head: &[u8]) -> Option<Vec<u8>> {
    let tiff = exif_segment(head)?;
    let tiff = Tiff::new(tiff)?;
    let ifd0 = tiff.u32(4)? as usize;
    let orientation = tiff.find(ifd0, TAG_ORIENTATION).filter(|o| (2..=8).contains(o)).map(|o| o as u16);
    let ifd1 = tiff.next_ifd(ifd0)?;
    let offset = tiff.find(ifd1, TAG_THUMBNAIL_OFFSET)? as usize;
    let length = tiff.find(ifd1, TAG_THUMBNAIL_LENGTH)? as usize;
    let thumb = tiff.data.get(offset..offset.checked_add(length)?)?;
    if !thumb.starts_with(&[0xFF, 0xD8]) {
        return None;
    }
    Some(match orientation {
        Some(o) => with_orientation(thumb, o),
        None => thumb.to_vec(),
    })
}

/// The TIFF data of the EXIF segment of a JPEG.
fn exif_segment(jpeg: &[u8]) -> Option<&[u8]> {
    if !jpeg.starts_with(&[0xFF, 0xD8]) {
        return None;
    }
    let mut i = 2;
    loop {
        let (&ff, &marker) = (jpeg.get(i)?, jpeg.get(i + 1)?);
        if ff != 0xFF {
            return None;
        }
        // Start of scan or end of image: the metadata segments are over.
        if marker == 0xDA || marker == 0xD9 {
            return None;
        }
        let len = u16::from_be_bytes([*jpeg.get(i + 2)?, *jpeg.get(i + 3)?]) as usize;
        let body = jpeg.get(i + 4..i + 2 + len)?;
        if marker == 0xE1
            && let Some(tiff) = body.strip_prefix(b"Exif\0\0")
        {
            return Some(tiff);
        }
        i += 2 + len;
    }
}

struct Tiff<'a> {
    data: &'a [u8],
    little_endian: bool,
}

impl<'a> Tiff<'a> {
    fn new(data: &'a [u8]) -> Option<Tiff<'a>> {
        let little_endian = match data.get(..4)? {
            b"II\x2A\x00" => true,
            b"MM\x00\x2A" => false,
            _ => return None,
        };
        Some(Tiff { data, little_endian })
    }

    fn u16(&self, at: usize) -> Option<u16> {
        let b: [u8; 2] = self.data.get(at..at + 2)?.try_into().ok()?;
        Some(if self.little_endian { u16::from_le_bytes(b) } else { u16::from_be_bytes(b) })
    }

    fn u32(&self, at: usize) -> Option<u32> {
        let b: [u8; 4] = self.data.get(at..at + 4)?.try_into().ok()?;
        Some(if self.little_endian { u32::from_le_bytes(b) } else { u32::from_be_bytes(b) })
    }

    /// The offset of the IFD that follows the one at `ifd`, if any.
    fn next_ifd(&self, ifd: usize) -> Option<usize> {
        let count = self.u16(ifd)? as usize;
        let next = self.u32(ifd + 2 + 12 * count)? as usize;
        (next != 0).then_some(next)
    }

    /// The value of a SHORT or LONG entry of the IFD at `ifd`.
    fn find(&self, ifd: usize, tag: u16) -> Option<u32> {
        let count = self.u16(ifd)? as usize;
        (0..count).map(|i| ifd + 2 + 12 * i).find(|&at| self.u16(at) == Some(tag)).and_then(|at| {
            match self.u16(at + 2)? {
                3 => self.u16(at + 8).map(u32::from),
                4 => self.u32(at + 8),
                _ => None,
            }
        })
    }
}

/// `jpeg` with an EXIF segment holding only `orientation`, right after the start marker.
fn with_orientation(jpeg: &[u8], orientation: u16) -> Vec<u8> {
    let mut tiff = b"II\x2A\x00\x08\x00\x00\x00".to_vec();
    tiff.extend(1u16.to_le_bytes());
    tiff.extend(TAG_ORIENTATION.to_le_bytes());
    tiff.extend(3u16.to_le_bytes());
    tiff.extend(1u32.to_le_bytes());
    tiff.extend(orientation.to_le_bytes());
    tiff.extend([0, 0]);
    tiff.extend(0u32.to_le_bytes());
    let mut out = Vec::with_capacity(jpeg.len() + 40);
    out.extend([0xFF, 0xD8, 0xFF, 0xE1]);
    out.extend(((2 + 6 + tiff.len()) as u16).to_be_bytes());
    out.extend(b"Exif\0\0");
    out.extend(tiff);
    out.extend(&jpeg[2..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tiny stand-in for the thumbnail JPEG.
    const THUMB: &[u8] = &[0xFF, 0xD8, 0xFF, 0xDB, 0x00, 0x02, 0xFF, 0xD9];

    /// A JPEG with an EXIF segment: IFD0 with the orientation, IFD1 pointing to [`THUMB`].
    fn photo(little_endian: bool, orientation: Option<u16>, jfif_first: bool) -> Vec<u8> {
        let u16b = |v: u16| if little_endian { v.to_le_bytes() } else { v.to_be_bytes() };
        let u32b = |v: u32| if little_endian { v.to_le_bytes() } else { v.to_be_bytes() };
        let entries0 = usize::from(orientation.is_some());
        let ifd1 = 8 + 2 + 12 * entries0 + 4;
        let data = ifd1 + 2 + 24 + 4;

        let mut tiff = if little_endian { b"II\x2A\x00".to_vec() } else { b"MM\x00\x2A".to_vec() };
        tiff.extend(u32b(8));
        tiff.extend(u16b(entries0 as u16));
        if let Some(o) = orientation {
            tiff.extend(u16b(TAG_ORIENTATION));
            tiff.extend(u16b(3));
            tiff.extend(u32b(1));
            tiff.extend(u16b(o));
            tiff.extend([0, 0]);
        }
        tiff.extend(u32b(ifd1 as u32));
        tiff.extend(u16b(2));
        for (tag, value) in [(TAG_THUMBNAIL_OFFSET, data as u32), (TAG_THUMBNAIL_LENGTH, THUMB.len() as u32)]
        {
            tiff.extend(u16b(tag));
            tiff.extend(u16b(4));
            tiff.extend(u32b(1));
            tiff.extend(u32b(value));
        }
        tiff.extend(u32b(0));
        tiff.extend(THUMB);

        let mut jpeg = vec![0xFF, 0xD8];
        if jfif_first {
            jpeg.extend([0xFF, 0xE0, 0x00, 0x10]);
            jpeg.extend(b"JFIF\0\x01\x01\x00\x00\x01\x00\x01\x00\x00");
        }
        jpeg.extend([0xFF, 0xE1]);
        jpeg.extend(((2 + 6 + tiff.len()) as u16).to_be_bytes());
        jpeg.extend(b"Exif\0\0");
        jpeg.extend(tiff);
        jpeg.extend([0xFF, 0xDA, 0x00, 0x02, 0x12, 0x34, 0xFF, 0xD9]);
        jpeg
    }

    #[test]
    fn finds_the_thumbnail_in_both_byte_orders() {
        for little_endian in [true, false] {
            for jfif_first in [false, true] {
                let jpeg = photo(little_endian, None, jfif_first);
                assert_eq!(exif_thumbnail(&jpeg).as_deref(), Some(THUMB), "{little_endian} {jfif_first}");
                assert_eq!(exif_thumbnail(&jpeg[..HEAD_LEN.min(jpeg.len())]).as_deref(), Some(THUMB));
            }
        }
        assert_eq!(exif_thumbnail(&photo(true, Some(1), false)).as_deref(), Some(THUMB));
    }

    #[test]
    fn a_turned_photo_gets_a_turned_thumbnail() {
        let thumb = exif_thumbnail(&photo(false, Some(6), false)).unwrap();
        assert!(thumb.ends_with(&THUMB[2..]));
        let segment = exif_segment(&thumb).unwrap();
        let tiff = Tiff::new(segment).unwrap();
        assert_eq!(tiff.find(8, TAG_ORIENTATION), Some(6));
    }

    #[test]
    fn no_thumbnail() {
        let jpeg = photo(true, Some(6), false);
        // Cut inside the EXIF segment.
        assert_eq!(exif_thumbnail(&jpeg[..40]), None);
        assert_eq!(exif_thumbnail(b"\x89PNG\r\n\x1a\n"), None);
        assert_eq!(exif_thumbnail(&crate::metadata::samples::jpeg_with_exif()), None);
        assert_eq!(exif_thumbnail(&[0xFF, 0xD8, 0xFF, 0xDA, 0x00, 0x02]), None);
    }
}
