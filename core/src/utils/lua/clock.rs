//! A read-only clock for scripts.
//!
//! The sandbox removes `os` as a whole, which also removed the only way a
//! script could put an honest date on a document. This module exposes the
//! minimum instead: the current time and civil-calendar conversions in UTC.
//! Nothing here can touch the filesystem, the process or the environment.

use std::time::{SystemTime, UNIX_EPOCH};

/// Seconds since the Unix epoch, or `0` if the system clock is before it.
pub(crate) fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs() as i64)
        .unwrap_or(0)
}

/// The civil date and time for an epoch offset, in UTC.
pub(crate) struct DateTime {
    pub(crate) year: i32,
    pub(crate) month: u32,
    pub(crate) day: u32,
    pub(crate) hour: u32,
    pub(crate) minute: u32,
    pub(crate) second: u32,
    /// `0` is Sunday, matching Lua's `os.date("%w")`.
    pub(crate) weekday: u32,
    /// `1`-based day of the year.
    pub(crate) yearday: u32,
}

impl DateTime {
    pub(crate) fn from_epoch(epoch: i64) -> Self {
        let days = epoch.div_euclid(86_400);
        let seconds = epoch.rem_euclid(86_400);
        let (year, month, day) = civil_from_days(days);
        Self {
            year,
            month,
            day,
            hour: (seconds / 3600) as u32,
            minute: (seconds % 3600 / 60) as u32,
            second: (seconds % 60) as u32,
            weekday: (days + 4).rem_euclid(7) as u32,
            yearday: day_of_year(year, month, day),
        }
    }

    pub(crate) fn iso8601(&self) -> String {
        format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
            self.year, self.month, self.day, self.hour, self.minute, self.second
        )
    }
}

fn is_leap(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap(year) => 29,
        _ => 28,
    }
}

fn day_of_year(year: i32, month: u32, day: u32) -> u32 {
    let mut total = day;
    for previous in 1..month {
        total += days_in_month(year, previous);
    }
    total
}

/// Civil date from a day count relative to 1970-01-01 (Howard Hinnant's algorithm).
fn civil_from_days(days: i64) -> (i32, u32, u32) {
    let shifted = days + 719_468;
    let era = if shifted >= 0 { shifted } else { shifted - 146_096 } / 146_097;
    let day_of_era = (shifted - era * 146_097) as u32;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era as i64 + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_prime + 2) / 5 + 1;
    let month = if month_prime < 10 { month_prime + 3 } else { month_prime - 9 };
    let year = if month <= 2 { year + 1 } else { year };
    (year as i32, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_epochs_convert_to_utc() {
        let start = DateTime::from_epoch(0);
        assert_eq!(start.iso8601(), "1970-01-01T00:00:00Z");
        assert_eq!(start.weekday, 4);
        assert_eq!(start.yearday, 1);

        let sample = DateTime::from_epoch(1_700_000_000);
        assert_eq!(sample.iso8601(), "2023-11-14T22:13:20Z");
        assert_eq!(sample.weekday, 2);
        assert_eq!(sample.yearday, 318);

        let leap = DateTime::from_epoch(99_705_600); // 1973-02-28T00:00:00Z
        assert_eq!(leap.iso8601(), "1973-02-28T00:00:00Z");
        assert_eq!(leap.yearday, 59);
        let next = DateTime::from_epoch(99_792_000); // 1973-03-01
        assert_eq!(next.iso8601(), "1973-03-01T00:00:00Z");
        assert_eq!(next.yearday, 60);
    }

    #[test]
    fn negative_epochs_are_handled() {
        let before = DateTime::from_epoch(-86_400);
        assert_eq!(before.iso8601(), "1969-12-31T00:00:00Z");
    }
}
