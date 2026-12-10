//! Dates and times as a phone shows them: a wall clock with no time zone.
//!
//! Photos are grouped by the day they were taken, where they were taken, so PhotoCoop keeps
//! the local wall-clock time of a photo and, when known, its offset from UTC. Conversions use
//! the proleptic Gregorian calendar (the day-count algorithms of Howard Hinnant).

use std::fmt;

/// The earliest year accepted from metadata or file names. Older values are defaults written
/// by devices with no clock (1970, or 1904 in video files).
pub const MIN_YEAR: i32 = 1990;
/// The latest year accepted from metadata or file names.
pub const MAX_YEAR: i32 = 2100;

/// A wall-clock date and time, with no time zone.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DateTime {
    pub year: i32,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

impl DateTime {
    /// A valid date and time, or `None`.
    pub fn new(year: i32, month: u8, day: u8, hour: u8, minute: u8, second: u8) -> Option<DateTime> {
        let valid = (1..=12).contains(&month)
            && day >= 1
            && day <= days_in_month(year, month)
            && hour < 24
            && minute < 60
            && second < 60;
        valid.then_some(DateTime { year, month, day, hour, minute, second })
    }

    /// The wall-clock time `secs` seconds after 1970-01-01 00:00:00 of the same clock.
    pub fn from_seconds(secs: i64) -> DateTime {
        let (year, month, day) = civil_from_days(secs.div_euclid(86_400));
        let rem = secs.rem_euclid(86_400);
        DateTime {
            year,
            month,
            day,
            hour: (rem / 3600) as u8,
            minute: (rem % 3600 / 60) as u8,
            second: (rem % 60) as u8,
        }
    }

    /// Seconds since 1970-01-01 00:00:00 of the same clock.
    pub fn seconds(&self) -> i64 {
        days_from_civil(self.year, self.month, self.day) * 86_400
            + i64::from(self.hour) * 3600
            + i64::from(self.minute) * 60
            + i64::from(self.second)
    }

    /// Whether the year is one a photo can plausibly have.
    pub fn is_plausible(&self) -> bool {
        (MIN_YEAR..=MAX_YEAR).contains(&self.year)
    }

    /// The same day, whatever the time.
    pub fn same_day(&self, other: &DateTime) -> bool {
        (self.year, self.month, self.day) == (other.year, other.month, other.day)
    }
}

impl fmt::Display for DateTime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
            self.year, self.month, self.day, self.hour, self.minute, self.second
        )
    }
}

pub fn is_leap_year(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

/// The number of days in `month` (1 to 12) of `year`; 0 for an invalid month.
pub fn days_in_month(year: i32, month: u8) -> u8 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap_year(year) => 29,
        2 => 28,
        _ => 0,
    }
}

/// Days from 1970-01-01 to the given date.
fn days_from_civil(year: i32, month: u8, day: u8) -> i64 {
    let y = i64::from(year) - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = i64::from(month);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The date `days` days after 1970-01-01.
fn civil_from_days(days: i64) -> (i32, u8, u8) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year as i32, month as u8, day as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dt(y: i32, mo: u8, d: u8, h: u8, mi: u8, s: u8) -> DateTime {
        DateTime::new(y, mo, d, h, mi, s).unwrap()
    }

    #[test]
    fn known_instants() {
        assert_eq!(DateTime::from_seconds(0), dt(1970, 1, 1, 0, 0, 0));
        assert_eq!(dt(2000, 3, 1, 0, 0, 0).seconds(), 951_868_800);
        assert_eq!(dt(2026, 11, 27, 20, 10, 3).seconds(), 1_795_810_203);
        assert_eq!(DateTime::from_seconds(-1), dt(1969, 12, 31, 23, 59, 59));
    }

    #[test]
    fn round_trips_every_day_for_three_centuries() {
        let start = dt(1900, 1, 1, 0, 0, 0).seconds();
        let end = dt(2200, 1, 1, 0, 0, 0).seconds();
        let mut secs = start;
        let mut previous = DateTime::from_seconds(start - 86_400);
        while secs < end {
            let day = DateTime::from_seconds(secs + 45_296);
            assert_eq!(day.seconds(), secs + 45_296);
            assert_eq!((day.hour, day.minute, day.second), (12, 34, 56));
            assert!(day > previous);
            previous = day;
            secs += 86_400;
        }
    }

    #[test]
    fn validates_fields() {
        assert!(DateTime::new(2024, 2, 29, 0, 0, 0).is_some());
        assert!(DateTime::new(2026, 2, 29, 0, 0, 0).is_none());
        assert!(DateTime::new(2000, 2, 29, 0, 0, 0).is_some());
        assert!(DateTime::new(1900, 2, 29, 0, 0, 0).is_none());
        assert!(DateTime::new(2026, 4, 31, 0, 0, 0).is_none());
        assert!(DateTime::new(2026, 13, 1, 0, 0, 0).is_none());
        assert!(DateTime::new(2026, 0, 1, 0, 0, 0).is_none());
        assert!(DateTime::new(2026, 1, 1, 24, 0, 0).is_none());
        assert!(DateTime::new(2026, 1, 1, 0, 60, 0).is_none());
        assert!(DateTime::new(2026, 1, 1, 0, 0, 60).is_none());
    }

    #[test]
    fn display_and_order() {
        assert_eq!(dt(2026, 1, 5, 7, 8, 9).to_string(), "2026-01-05 07:08:09");
        assert!(dt(2026, 1, 5, 7, 8, 9) < dt(2026, 2, 1, 0, 0, 0));
        assert!(dt(2026, 1, 5, 7, 8, 9).same_day(&dt(2026, 1, 5, 23, 0, 0)));
        assert!(!dt(1970, 1, 1, 0, 0, 0).is_plausible());
        assert!(dt(2026, 1, 1, 0, 0, 0).is_plausible());
    }
}
