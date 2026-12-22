//! UTC date and time helpers.
//!
//! Mailroom uses the file's modification time in UTC for `{year}`, `{month}`
//! and `{day}`, and UTC timestamps for run ids. The calendar conversion is a
//! small hand-written algorithm, so the project needs no date library.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Seconds since the Unix epoch. Times before 1970 count as zero.
fn unix_secs(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH)
        .unwrap_or(Duration::ZERO)
        .as_secs()
}

/// Convert a time to `(run_id_stamp, iso_utc)`, for example
/// `("20261222-101500Z", "2026-12-22T10:15:00Z")`.
pub fn format_utc(time: SystemTime) -> (String, String) {
    let secs = unix_secs(time);
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let (year, month, day) = civil_from_days(days);
    let (hour, minute, second) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    (
        format!("{year:04}{month:02}{day:02}-{hour:02}{minute:02}{second:02}Z"),
        format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z"),
    )
}

/// UTC calendar date of a time.
pub fn civil_date_utc(time: SystemTime) -> (u32, u32, u32) {
    let secs = unix_secs(time);
    let (year, month, day) = civil_from_days((secs / 86_400) as i64);
    (year as u32, month, day)
}

/// Days since 1970-01-01 to a proleptic Gregorian date (Howard Hinnant's algorithm).
pub(crate) fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if month <= 2 { year + 1 } else { year }, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_dates_match_known_days() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(19_723), (2024, 1, 1));
        assert_eq!(civil_from_days(19_782), (2024, 2, 29));
        assert_eq!(civil_from_days(19_783), (2024, 3, 1));
        assert_eq!(civil_from_days(20_712), (2026, 9, 16));
    }

    #[test]
    fn utc_formatting_is_stable() {
        let time = UNIX_EPOCH + Duration::from_secs(1_797_931_020);
        let (stamp, iso) = format_utc(time);
        assert_eq!(stamp, "20261222-091700Z");
        assert_eq!(iso, "2026-12-22T09:17:00Z");
        assert_eq!(civil_date_utc(time), (2026, 12, 22));
    }
}
