//! Human-readable sizes, speeds and dates for the CLI output.

use std::time::Duration;

/// `1234567` -> `1.2 MB` (decimal units, like Windows Explorer's transfer dialog speeds).
pub fn bytes(n: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = n as f64;
    let mut unit = 0;
    while value >= 1000.0 && unit < UNITS.len() - 1 {
        value /= 1000.0;
        unit += 1;
    }
    if unit == 0 { format!("{n} B") } else { format!("{value:.1} {}", UNITS[unit]) }
}

/// Megabytes per second, `-` when nothing was measured.
pub fn speed(bytes: u64, elapsed: Duration) -> String {
    let secs = elapsed.as_secs_f64();
    if secs <= 0.0 || bytes == 0 { "-".into() } else { format!("{:.1} MB/s", bytes as f64 / 1e6 / secs) }
}

/// Items per second, `-` when nothing was measured.
pub fn rate(count: usize, elapsed: Duration) -> String {
    let secs = elapsed.as_secs_f64();
    if secs <= 0.0 || count == 0 { "-".into() } else { format!("{:.0}/s", count as f64 / secs) }
}

pub fn secs(elapsed: Duration) -> String {
    format!("{:.2} s", elapsed.as_secs_f64())
}

/// Unix seconds -> `YYYY-MM-DD HH:MM:SS`, without time-zone conversion.
pub fn datetime(unix: i64) -> String {
    photocoop_core::datetime::DateTime::from_seconds(unix).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(bytes(0), "0 B");
        assert_eq!(bytes(999), "999 B");
        assert_eq!(bytes(1_234_567), "1.2 MB");
        assert_eq!(bytes(128_000_000_000), "128.0 GB");
    }

    #[test]
    fn speeds() {
        assert_eq!(speed(10_000_000, Duration::from_secs(2)), "5.0 MB/s");
        assert_eq!(speed(0, Duration::from_secs(2)), "-");
        assert_eq!(rate(300, Duration::from_secs(3)), "100/s");
    }

    #[test]
    fn dates() {
        assert_eq!(datetime(0), "1970-01-01 00:00:00");
        assert_eq!(datetime(1_786_026_612), "2026-08-06 14:30:12");
        assert_eq!(datetime(951_782_400), "2000-02-29 00:00:00");
        assert_eq!(datetime(-1), "1969-12-31 23:59:59");
    }
}
