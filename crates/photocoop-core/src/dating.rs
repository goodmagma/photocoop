//! When a photo was taken, from the best clue available.
//!
//! In order: the EXIF date of the shot, the date in the file name, the creation time of a video,
//! the EXIF date of the last change, the file's modification time. The result is the local
//! wall-clock time, which decides the year and month folder in the archive, the group in the
//! gallery, and the date of the copy in the file manager.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::datetime::DateTime;
use crate::metadata::Metadata;
use crate::name_date;
use crate::platform::local_offset_at;
use crate::source::Clock;

/// Where a date comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DateSource {
    Exif,
    FileName,
    Video,
    Modified,
}

impl DateSource {
    pub fn as_str(self) -> &'static str {
        match self {
            DateSource::Exif => "exif",
            DateSource::FileName => "filename",
            DateSource::Video => "video",
            DateSource::Modified => "modified",
        }
    }

    pub fn parse(s: &str) -> Option<DateSource> {
        [DateSource::Exif, DateSource::FileName, DateSource::Video, DateSource::Modified]
            .into_iter()
            .find(|d| d.as_str() == s)
    }
}

/// When a photo was taken.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Taken {
    /// Local wall-clock time.
    pub local: DateTime,
    /// Offset of that wall clock from UTC in seconds, when known.
    pub offset: Option<i32>,
    /// Whether the time of day is known, not only the day.
    pub has_time: bool,
    pub source: DateSource,
}

/// The capture time of a file named `file_name`, from its metadata if it was read, and from
/// its modification time as reported by a source with the given clock.
pub fn taken(file_name: &str, meta: Option<&Metadata>, modified: Option<i64>, clock: Clock) -> Option<Taken> {
    if let Some((local, offset)) = meta.and_then(|m| m.exif_taken) {
        return Some(Taken { local, offset, has_time: true, source: DateSource::Exif });
    }
    let modified = modified.and_then(|m| from_modified(m, clock));
    if let Some(found) = name_date::parse(file_name) {
        let mut result = if found.utc {
            from_utc(found.date.seconds(), DateSource::FileName)
        } else {
            Taken { local: found.date, offset: None, has_time: found.has_time, source: DateSource::FileName }
        };
        // WhatsApp names give the day only: the modification time, if it falls on that day,
        // gives the time too. Not midnight: copies have it when the time is not known (see
        // `time_of_copy`).
        if !found.has_time
            && let Some(m) = modified
            && m.local.same_day(&found.date)
            && m.local != found.date
        {
            result.local = m.local;
            result.offset = m.offset;
            result.has_time = true;
        }
        return Some(result);
    }
    if let Some(created) = meta.and_then(|m| m.video_created) {
        return Some(from_utc(created, DateSource::Video));
    }
    if let Some((local, offset)) = meta.and_then(|m| m.exif_changed) {
        return Some(Taken { local, offset, has_time: true, source: DateSource::Exif });
    }
    modified
}

/// The modification time to give to a copy, so that the file manager shows the date of the photo:
/// the one the phone has may be that of a move to a new phone, years later. It is the wall clock
/// where the photo was taken, as the computer shows it, so the day is always that of the archive.
/// `None` when nothing is better than the modification time of the original.
pub fn time_of_copy(taken: Option<&Taken>) -> Option<SystemTime> {
    let taken = taken.filter(|t| t.source != DateSource::Modified)?;
    let wall = taken.local.seconds();
    // The offset is that of an instant, not of a wall clock: a first guess finds the instant.
    let near = wall - i64::from(local_offset_at(wall));
    let utc = wall - i64::from(local_offset_at(near));
    Some(UNIX_EPOCH + Duration::from_secs(u64::try_from(utc).ok()?))
}

fn from_modified(modified: i64, clock: Clock) -> Option<Taken> {
    let taken = match clock {
        Clock::Utc => from_utc(modified, DateSource::Modified),
        Clock::WallClock => Taken {
            local: DateTime::from_seconds(modified),
            offset: None,
            has_time: true,
            source: DateSource::Modified,
        },
    };
    taken.local.is_plausible().then_some(taken)
}

/// An instant in Unix seconds, on the computer's wall clock.
fn from_utc(utc: i64, source: DateSource) -> Taken {
    let offset = local_offset_at(utc);
    Taken {
        local: DateTime::from_seconds(utc + i64::from(offset)),
        offset: Some(offset),
        has_time: true,
        source,
    }
}

/// A source's modification time in Unix seconds (UTC), e.g. to give the same date to a copy.
/// Wall-clock times are converted with the computer's time zone.
pub fn modified_utc(modified: i64, clock: Clock) -> i64 {
    match clock {
        Clock::Utc => modified,
        Clock::WallClock => modified - i64::from(local_offset_at(modified)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dt(y: i32, mo: u8, d: u8, h: u8, mi: u8, s: u8) -> DateTime {
        DateTime::new(y, mo, d, h, mi, s).unwrap()
    }

    #[test]
    fn exif_wins() {
        let meta =
            Metadata { exif_taken: Some((dt(2025, 7, 1, 10, 0, 0), Some(7200))), ..Metadata::default() };
        let t = taken("IMG_20261127_201003.jpg", Some(&meta), Some(0), Clock::WallClock).unwrap();
        assert_eq!((t.local, t.offset, t.source), (dt(2025, 7, 1, 10, 0, 0), Some(7200), DateSource::Exif));
    }

    #[test]
    fn file_name_beats_video_and_modified() {
        let meta = Metadata { video_created: Some(1_000_000_000), ..Metadata::default() };
        let t = taken("VID_20261127_201003.mp4", Some(&meta), Some(1_000_000_000), Clock::WallClock).unwrap();
        assert_eq!(
            (t.local, t.source, t.has_time),
            (dt(2026, 11, 27, 20, 10, 3), DateSource::FileName, true)
        );
    }

    #[test]
    fn whatsapp_day_takes_the_time_from_the_same_day() {
        let same_day = dt(2026, 11, 25, 18, 30, 0).seconds();
        let t = taken("IMG-20261125-WA0001.jpg", None, Some(same_day), Clock::WallClock).unwrap();
        assert_eq!(
            (t.local, t.has_time, t.source),
            (dt(2026, 11, 25, 18, 30, 0), true, DateSource::FileName)
        );

        let later = dt(2026, 12, 2, 9, 0, 0).seconds();
        let t = taken("IMG-20261125-WA0001.jpg", None, Some(later), Clock::WallClock).unwrap();
        assert_eq!((t.local, t.has_time), (dt(2026, 11, 25, 0, 0, 0), false));
    }

    #[test]
    fn the_name_beats_the_date_of_an_edit() {
        let edited = dt(2023, 8, 1, 10, 0, 0);
        let meta = Metadata { exif_changed: Some((edited, None)), ..Metadata::default() };
        let later = Some(dt(2024, 2, 3, 9, 0, 0).seconds());
        let t = taken("IMG_20200713_101010.jpg", Some(&meta), later, Clock::WallClock).unwrap();
        assert_eq!((t.local, t.source), (dt(2020, 7, 13, 10, 10, 10), DateSource::FileName));
        // With no date in the name it is still better than that of the file.
        let t = taken("photo.jpg", Some(&meta), later, Clock::WallClock).unwrap();
        assert_eq!((t.local, t.source), (edited, DateSource::Exif));
    }

    #[test]
    fn a_copy_has_the_date_of_the_photo() {
        // Winter, summer, the hours around the changes of the clock in Europe and in America, and
        // a photo taken where it was still the year before.
        for (local, offset) in [
            (dt(2020, 1, 15, 12, 0, 0), None),
            (dt(2020, 7, 13, 10, 10, 10), None),
            (dt(2021, 3, 28, 0, 0, 0), None),
            (dt(2021, 3, 28, 5, 0, 0), None),
            (dt(2021, 10, 31, 0, 0, 0), None),
            (dt(2021, 11, 7, 0, 0, 0), None),
            (dt(2020, 12, 31, 20, 0, 0), Some(-18_000)),
        ] {
            let photo = Taken { local, offset, has_time: true, source: DateSource::Exif };
            let time = time_of_copy(Some(&photo)).unwrap().duration_since(UNIX_EPOCH).unwrap();
            let shown = from_modified(time.as_secs() as i64, Clock::Utc).unwrap();
            assert_eq!(shown.local, local);
        }
        let file = Taken {
            local: dt(2020, 1, 1, 0, 0, 0),
            offset: None,
            has_time: true,
            source: DateSource::Modified,
        };
        assert_eq!((time_of_copy(Some(&file)), time_of_copy(None)), (None, None));
    }

    #[test]
    fn a_copy_with_only_the_day_does_not_get_a_time() {
        let name = "IMG-20261125-WA0001.jpg";
        let photo = taken(name, None, None, Clock::WallClock).unwrap();
        let time = time_of_copy(Some(&photo)).unwrap().duration_since(UNIX_EPOCH).unwrap();
        assert_eq!(taken(name, None, Some(time.as_secs() as i64), Clock::Utc), Some(photo));
    }

    #[test]
    fn video_then_modified() {
        let meta = Metadata { video_created: Some(1_795_806_603), ..Metadata::default() };
        let t = taken("clip.mp4", Some(&meta), Some(0), Clock::WallClock).unwrap();
        assert_eq!(t.source, DateSource::Video);
        assert_eq!(t.local.seconds() - 1_795_806_603, i64::from(t.offset.unwrap()));

        let wall = dt(2026, 3, 4, 5, 6, 7).seconds();
        let t = taken("clip.mp4", None, Some(wall), Clock::WallClock).unwrap();
        assert_eq!((t.local, t.offset, t.source), (dt(2026, 3, 4, 5, 6, 7), None, DateSource::Modified));

        let t = taken("clip.mp4", None, Some(wall), Clock::Utc).unwrap();
        assert_eq!(t.local.seconds() - wall, i64::from(t.offset.unwrap()));
    }

    #[test]
    fn implausible_modified_times_are_no_date() {
        assert_eq!(taken("clip.mp4", None, Some(0), Clock::WallClock), None);
        assert_eq!(taken("clip.mp4", None, None, Clock::Utc), None);
    }

    #[test]
    fn date_sources_round_trip() {
        for s in [DateSource::Exif, DateSource::FileName, DateSource::Video, DateSource::Modified] {
            assert_eq!(DateSource::parse(s.as_str()), Some(s));
        }
    }
}
