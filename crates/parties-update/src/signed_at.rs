//! When a manifest was signed.
//!
//! A manifest says it as `2026-12-22T10:20:30Z`: UTC, to the second, one
//! way to write it. It is what tells a manifest from an earlier one of the
//! same channel, so that whoever holds the feed cannot hand out one that
//! was replaced.

use core::fmt;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const DAY: u64 = 24 * 60 * 60;

/// The last second a manifest can name: the end of the year 9999, the last
/// one with four digits.
const LAST: u64 = 253_402_300_799;

/// A moment in UTC, to the second.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct SignedAt(u64);

impl SignedAt {
    /// The second of `time`. `None` before 1970 and after 9999.
    #[must_use]
    pub fn of(time: SystemTime) -> Option<Self> {
        let seconds = time.duration_since(UNIX_EPOCH).ok()?.as_secs();
        (seconds <= LAST).then_some(Self(seconds))
    }

    /// Reads what [`Display`](fmt::Display) writes, and nothing else.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        // Twenty characters, all ASCII: the slices below are of digits.
        if text.len() != "0000-00-00T00:00:00Z".len() || !text.is_ascii() {
            return None;
        }
        let number = |from: usize, to: usize| -> Option<u64> { text.get(from..to)?.parse().ok() };
        let days = days_before(number(0, 4)?, number(5, 7)?, number(8, 10)?)?;
        let read =
            Self(days * DAY + number(11, 13)? * 3600 + number(14, 16)? * 60 + number(17, 19)?);
        // Whatever is not a moment (the 30th of February, 25 o'clock), or
        // is written another way, comes back as another text.
        (read.0 <= LAST && read.to_string() == text).then_some(read)
    }

    /// How long ago it was at `now`. Zero when it is still to come.
    #[must_use]
    pub fn age(self, now: SystemTime) -> Duration {
        now.duration_since(UNIX_EPOCH + Duration::from_secs(self.0))
            .unwrap_or_default()
    }
}

impl fmt::Display for SignedAt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (year, month, day) = date_of(self.0 / DAY);
        let second = self.0 % DAY;
        write!(
            f,
            "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
            second / 3600,
            second / 60 % 60,
            second % 60
        )
    }
}

/// The days from the 1st of March of the year 0 to 1970.
const MARCH_0_TO_1970: u64 = 719_468;
/// The days of 400 years of the Gregorian calendar, after which it repeats.
const DAYS_OF_400_YEARS: u64 = 146_097;

/// The days from the 1st of January 1970 to a date. Years are counted from
/// March, so that the day a leap year has more is the last one of its year.
fn days_before(year: u64, month: u64, day: u64) -> Option<u64> {
    if !(1970..=9999).contains(&year) || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let (year, month) = if month > 2 {
        (year, month - 3)
    } else {
        (year - 1, month + 9)
    };
    let days = 365 * year + year / 4 - year / 100 + year / 400 + (153 * month + 2) / 5 + day - 1;
    days.checked_sub(MARCH_0_TO_1970)
}

/// The date so many days after the 1st of January 1970.
fn date_of(days: u64) -> (u64, u64, u64) {
    let days = days + MARCH_0_TO_1970;
    let (era, day) = (days / DAYS_OF_400_YEARS, days % DAYS_OF_400_YEARS);
    let year = (day - day / 1460 + day / 36_524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let month = (5 * day + 2) / 153;
    let day = day - (153 * month + 2) / 5 + 1;
    let year = era * 400 + year;
    if month < 10 {
        (year, month + 3, day)
    } else {
        (year + 1, month - 9, day)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_moment_is_written_as_the_calendar_has_it() {
        for (seconds, text) in [
            (0, "1970-01-01T00:00:00Z"),
            (951_782_400, "2000-02-29T00:00:00Z"),
            (951_868_799, "2000-02-29T23:59:59Z"),
            (1_000_000_000, "2001-09-09T01:46:40Z"),
            (1_234_567_890, "2009-02-13T23:31:30Z"),
            (4_107_542_400, "2100-03-01T00:00:00Z"),
            (LAST, "9999-12-31T23:59:59Z"),
        ] {
            assert_eq!(SignedAt(seconds).to_string(), text);
            assert_eq!(SignedAt::parse(text), Some(SignedAt(seconds)), "{text}");
        }
        // Every day until 2170 reads back, and is the day after the one
        // before it.
        let mut before = String::new();
        for day in 0..73_000 {
            let text = SignedAt(day * DAY + 7).to_string();
            assert!(text > before, "{text} after {before}");
            assert_eq!(SignedAt::parse(&text), Some(SignedAt(day * DAY + 7)));
            before = text;
        }
        assert_eq!(before, "2169-11-12T00:00:07Z");
    }

    #[test]
    fn what_is_no_moment_is_refused() {
        for text in [
            "",
            "2026-12-22",
            "2026-12-22T10:20:30",
            "2026-12-22T10:20:30z",
            "2026-12-22 10:20:30Z",
            "2026-02-29T10:20:30Z",
            "2026-13-01T10:20:30Z",
            "2026-00-01T10:20:30Z",
            "2026-12-00T10:20:30Z",
            "2026-12-22T24:00:00Z",
            "2026-12-22T10:60:30Z",
            "2026-12-22T10:20:60Z",
            "1969-12-31T23:59:59Z",
            "+026-12-22T10:20:30Z",
            "2026-+2-22T10:20:30Z",
            "2026-12-22T10:20:3\u{e9}",
        ] {
            assert_eq!(SignedAt::parse(text), None, "{text}");
        }
    }

    #[test]
    fn an_age_is_never_negative() {
        let signed = SignedAt(1_000);
        let at = |seconds| UNIX_EPOCH + Duration::from_secs(seconds);
        assert_eq!(signed.age(at(1_060)), Duration::from_secs(60));
        assert_eq!(signed.age(at(900)), Duration::ZERO);
        assert_eq!(SignedAt::of(at(1_000)), Some(signed));
        assert_eq!(SignedAt::of(at(LAST + 1)), None);
    }
}
