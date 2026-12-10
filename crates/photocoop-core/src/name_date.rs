//! Dates in file names.
//!
//! Phone apps put the date of a photo in its file name. Reading it costs nothing, so the
//! photos of a phone can be grouped by period as soon as they are listed, before any file is
//! read. Names seen on Android:
//!
//! | Name | App |
//! |---|---|
//! | `IMG_20261127_201003.jpg`, `VID_20261127_201003.mp4` | most cameras |
//! | `20261127_201003.jpg` | Samsung camera |
//! | `PXL_20261127_201003123.jpg` | Google Pixel camera, in UTC |
//! | `IMG-20261127-WA0001.jpg` | WhatsApp: day only |
//! | `Screenshot_20261127-201003.png` | screenshots |
//! | `Screenshot_2026-11-27-20-10-03-123_com.app.jpg` | screenshots on some phones |
//! | `WhatsApp Image 2026-11-27 at 20.10.03.jpeg` | WhatsApp on a computer |
//! | `FB_IMG_1795810203123.jpg` | Unix time in milliseconds, in UTC |

use crate::datetime::{DateTime, MAX_YEAR, MIN_YEAR};

/// A date found in a file name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NameDate {
    /// The date and, if [`NameDate::has_time`], the time; otherwise midnight.
    pub date: DateTime,
    /// Whether the name holds the time of day too.
    pub has_time: bool,
    /// Whether the time is UTC rather than the local wall clock.
    pub utc: bool,
}

/// Finds the date in a file name, if it has one.
pub fn parse(file_name: &str) -> Option<NameDate> {
    // The whole name is scanned: extensions hold no dates, and `HH.MM.SS` times hold dots.
    let utc = file_name.starts_with("PXL_");
    let bytes = file_name.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if !bytes[i].is_ascii_digit() {
            i += 1;
            continue;
        }
        let start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        if let Some(found) = date_at(file_name, start, i, utc) {
            return Some(found);
        }
    }
    None
}

/// Tries to read a date from the digit run `name[start..end]` and what follows it.
fn date_at(name: &str, start: usize, end: usize, utc: bool) -> Option<NameDate> {
    let run = &name[start..end];
    match run.len() {
        // YYYYMMDD, maybe followed by a separator and HHMMSS.
        8 => {
            let date = ymd(num(&run[0..4])?, num(&run[4..6])?, num(&run[6..8])?)?;
            Some(with_time(date, time_after(name, end), utc))
        }
        // YYYYMMDDHHMMSS.
        14 => {
            let date = ymd(num(&run[0..4])?, num(&run[4..6])?, num(&run[6..8])?)?;
            let time = hms(num(&run[8..10])?, num(&run[10..12])?, num(&run[12..14])?);
            Some(with_time(date, time, utc))
        }
        // YYYY-MM-DD, maybe followed by a separator and a time.
        4 => {
            let rest = &name[end..];
            let (month, rest) = two_digits_after_separator(rest)?;
            let (day, rest) = two_digits_after_separator(rest)?;
            if rest.as_bytes().first().is_some_and(u8::is_ascii_digit) {
                return None;
            }
            let date = ymd(num(run)?, month, day)?;
            let consumed = name.len() - rest.len();
            Some(with_time(date, time_after(name, consumed), utc))
        }
        // Unix time in milliseconds.
        13 => {
            let millis: i64 = run.parse().ok()?;
            let date = DateTime::from_seconds(millis.div_euclid(1000));
            date.is_plausible().then_some(NameDate { date, has_time: true, utc: true })
        }
        _ => None,
    }
}

fn with_time(date: DateTime, time: Option<(u8, u8, u8)>, utc: bool) -> NameDate {
    match time {
        Some((hour, minute, second)) => {
            NameDate { date: DateTime { hour, minute, second, ..date }, has_time: true, utc }
        }
        None => NameDate { date, has_time: false, utc },
    }
}

/// A time right after a date that ends at `pos`: a separator (`_`, `-`, a space, `T` or
/// ` at `), then `HHMMSS` (extra digits are fractions of a second) or `HH.MM.SS` with `.`,
/// `-`, `_` or `:` between the fields.
fn time_after(name: &str, pos: usize) -> Option<(u8, u8, u8)> {
    let rest = &name[pos..];
    let rest = rest.strip_prefix(" at ").or_else(|| rest.strip_prefix(['_', '-', ' ', 'T']))?;
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    if (6..=9).contains(&digits) {
        return hms(num(&rest[0..2])?, num(&rest[2..4])?, num(&rest[4..6])?);
    }
    if digits != 2 {
        return None;
    }
    let hour = num(&rest[0..2])?;
    let (minute, rest) = two_digits_after_separator(&rest[2..])?;
    let (second, _) = two_digits_after_separator(rest)?;
    hms(hour, minute, second)
}

/// Reads `-12`, `_12`, `.12` or `:12` at the start of `s`.
fn two_digits_after_separator(s: &str) -> Option<(u8, &str)> {
    let rest = s.strip_prefix(['-', '_', '.', ':'])?;
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    (digits == 2).then(|| Some((num(&rest[0..2])?, &rest[2..]))).flatten()
}

fn num<T: std::str::FromStr>(s: &str) -> Option<T> {
    s.parse().ok()
}

fn ymd(year: i32, month: u8, day: u8) -> Option<DateTime> {
    if !(MIN_YEAR..=MAX_YEAR).contains(&year) {
        return None;
    }
    DateTime::new(year, month, day, 0, 0, 0)
}

fn hms(hour: u8, minute: u8, second: u8) -> Option<(u8, u8, u8)> {
    (hour < 24 && minute < 60 && second < 60).then_some((hour, minute, second))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn full(file_name: &str) -> Option<String> {
        parse(file_name).map(|d| {
            let mut s = d.date.to_string();
            if !d.has_time {
                s.truncate(10);
            }
            if d.utc {
                s.push_str(" UTC");
            }
            s
        })
    }

    #[test]
    fn camera_names() {
        assert_eq!(full("IMG_20261127_201003.jpg").as_deref(), Some("2026-11-27 20:10:03"));
        assert_eq!(full("VID_20261127_201003.mp4").as_deref(), Some("2026-11-27 20:10:03"));
        assert_eq!(full("20261127_201003.jpg").as_deref(), Some("2026-11-27 20:10:03"));
        assert_eq!(full("20261127_201003(1).jpg").as_deref(), Some("2026-11-27 20:10:03"));
        assert_eq!(full("MVIMG_20261127_201003.jpg").as_deref(), Some("2026-11-27 20:10:03"));
        assert_eq!(full("IMG_20261127_201003_BURST001_COVER.jpg").as_deref(), Some("2026-11-27 20:10:03"));
        assert_eq!(full("IMG_20261127201003.jpg").as_deref(), Some("2026-11-27 20:10:03"));
    }

    #[test]
    fn pixel_names_are_utc() {
        assert_eq!(full("PXL_20261127_201003123.jpg").as_deref(), Some("2026-11-27 20:10:03 UTC"));
        assert_eq!(full("PXL_20261127_201003123.MP.jpg").as_deref(), Some("2026-11-27 20:10:03 UTC"));
    }

    #[test]
    fn whatsapp_names_have_the_day_only() {
        assert_eq!(full("IMG-20261125-WA0001.jpg").as_deref(), Some("2026-11-25"));
        assert_eq!(full("VID-20261125-WA0003.mp4").as_deref(), Some("2026-11-25"));
        assert_eq!(
            full("WhatsApp Image 2026-11-27 at 20.10.03.jpeg").as_deref(),
            Some("2026-11-27 20:10:03")
        );
        assert_eq!(
            full("WhatsApp Image 2026-11-27 at 20.10.03 (1).jpeg").as_deref(),
            Some("2026-11-27 20:10:03")
        );
    }

    #[test]
    fn screenshot_names() {
        assert_eq!(full("Screenshot_20261127-201003.png").as_deref(), Some("2026-11-27 20:10:03"));
        assert_eq!(
            full("Screenshot_20261127_201003_com.whatsapp.jpg").as_deref(),
            Some("2026-11-27 20:10:03")
        );
        assert_eq!(
            full("Screenshot_2026-11-27-20-10-03-123_com.android.chrome.jpg").as_deref(),
            Some("2026-11-27 20:10:03")
        );
        assert_eq!(full("signal-2026-11-27-201003_001.jpeg").as_deref(), Some("2026-11-27 20:10:03"));
    }

    #[test]
    fn unix_milliseconds() {
        assert_eq!(full("FB_IMG_1795810203123.jpg").as_deref(), Some("2026-11-27 20:10:03 UTC"));
        assert_eq!(full("1795810203123.jpg").as_deref(), Some("2026-11-27 20:10:03 UTC"));
        assert_eq!(full("0000000000123.jpg"), None);
    }

    #[test]
    fn invalid_times_keep_the_day() {
        assert_eq!(full("IMG_20261127_256003.jpg").as_deref(), Some("2026-11-27"));
        assert_eq!(full("IMG_20261127_2010.jpg").as_deref(), Some("2026-11-27"));
    }

    #[test]
    fn names_without_dates() {
        for name in [
            "DSC_0001.JPG",
            "IMG_1234.jpg",
            "IMG_12345678.jpg",
            "photo.jpg",
            "IMG_20261340_101010.jpg",
            "IMG_19691231_101010.jpg",
            "2026-11.jpg",
            "2026-11-271.jpg",
            "",
        ] {
            assert_eq!(parse(name), None, "{name}");
        }
    }

    #[test]
    fn later_runs_are_tried_when_the_first_is_not_a_date() {
        assert_eq!(full("1234_20261127_201003.jpg").as_deref(), Some("2026-11-27 20:10:03"));
    }
}
