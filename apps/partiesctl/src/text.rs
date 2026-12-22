//! Text on its way to a terminal, and the small values a command line
//! writes as text: durations and instants.
//!
//! Everything a server sends as text (names, topics, reasons, labels) is
//! data. Before it is printed, every character that a terminal would act on
//! or that changes how the line reads is made visible ([`visible`]): the
//! control characters, the characters that change the writing direction, and
//! the ones that have no width. Nothing is ever interpreted.

use core::fmt::Write as _;
use core::time::Duration;
use std::borrow::Cow;

/// Whether a character is written as an escape instead of as itself: a
/// control character, a line or paragraph separator, or a format character
/// (the marks and overrides of the writing direction, the characters without
/// a width, the tag characters).
#[must_use]
pub fn is_hidden(character: char) -> bool {
    character.is_control()
        || matches!(
            character,
            '\u{00AD}'
                | '\u{061C}'
                | '\u{180E}'
                | '\u{200B}'..='\u{200F}'
                | '\u{2028}'..='\u{202E}'
                | '\u{2060}'..='\u{206F}'
                | '\u{FEFF}'
                | '\u{FFF9}'..='\u{FFFB}'
                | '\u{E0001}'
                | '\u{E0020}'..='\u{E007F}'
        )
}

/// Text of a server as a terminal may show it: a hidden character
/// ([`is_hidden`]) is written as `\n`, `\r`, `\t` or `\u{…}`, and a
/// backslash as `\\`, so that what is printed says exactly what the text
/// holds.
#[must_use]
pub fn visible(text: &str) -> Cow<'_, str> {
    if !text
        .chars()
        .any(|character| character == '\\' || is_hidden(character))
    {
        return Cow::Borrowed(text);
    }
    let mut shown = String::with_capacity(text.len() + 8);
    for character in text.chars() {
        match character {
            '\\' => shown.push_str("\\\\"),
            '\n' => shown.push_str("\\n"),
            '\r' => shown.push_str("\\r"),
            '\t' => shown.push_str("\\t"),
            hidden if is_hidden(hidden) => {
                // Writing to a `String` cannot fail.
                let _ = write!(shown, "\\u{{{:x}}}", u32::from(hidden));
            }
            plain => shown.push(plain),
        }
    }
    Cow::Owned(shown)
}

/// The seconds of a minute, an hour, a day and a week.
const UNITS: [(char, u64); 5] = [
    ('w', 7 * 24 * 3600),
    ('d', 24 * 3600),
    ('h', 3600),
    ('m', 60),
    ('s', 1),
];

/// Reads a duration: a number of seconds (`90`), or numbers with units
/// (`90s`, `10m`, `2h`, `7d`, `1w`, `1h30m`).
///
/// # Errors
///
/// A sentence for the user when the text is not a duration or does not fit
/// 32 bits of seconds.
pub fn parse_duration(text: &str) -> Result<Duration, String> {
    let bad = || format!("`{text}` is not a duration (examples: 90, 90s, 10m, 2h, 7d, 1w, 1h30m)");
    if text.is_empty() || !text.is_ascii() {
        return Err(bad());
    }
    let mut total: u64 = 0;
    let mut digits = String::new();
    let mut units_seen = 0;
    for character in text.chars() {
        if character.is_ascii_digit() {
            digits.push(character);
            continue;
        }
        let unit = UNITS
            .iter()
            .find(|(unit, _)| *unit == character.to_ascii_lowercase())
            .ok_or_else(bad)?;
        let count: u64 = digits.parse().map_err(|_| bad())?;
        digits.clear();
        units_seen += 1;
        total = count
            .checked_mul(unit.1)
            .and_then(|seconds| total.checked_add(seconds))
            .ok_or_else(bad)?;
    }
    if !digits.is_empty() {
        // A bare number is seconds; after a unit it would be ambiguous.
        if units_seen > 0 {
            return Err(bad());
        }
        total = digits.parse().map_err(|_| bad())?;
    }
    if total > u64::from(u32::MAX) {
        return Err(format!("`{text}` is too long a duration"));
    }
    Ok(Duration::from_secs(total))
}

/// Reads a duration as whole seconds that fit 32 bits.
///
/// # Errors
///
/// As [`parse_duration`].
pub fn parse_seconds(text: &str) -> Result<u32, String> {
    let duration = parse_duration(text)?;
    u32::try_from(duration.as_secs()).map_err(|_| format!("`{text}` is too long a duration"))
}

/// A number of seconds as people read it: `1h30m`, `45s`, `0s`.
#[must_use]
pub fn duration(seconds: u64) -> String {
    if seconds == 0 {
        return "0s".to_owned();
    }
    let mut left = seconds;
    let mut text = String::new();
    for (unit, length) in UNITS {
        let count = left / length;
        left %= length;
        if count > 0 {
            let _ = write!(text, "{count}{unit}");
        }
    }
    text
}

/// A point in time on the command line: an instant, or "that long ago".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Moment {
    /// Milliseconds since the Unix epoch.
    At(u64),
    /// That long before the command runs.
    Ago(Duration),
}

impl Moment {
    /// The instant in milliseconds since the Unix epoch, given the clock.
    #[must_use]
    pub fn resolve(self, now_ms: u64) -> u64 {
        match self {
            Self::At(at) => at,
            Self::Ago(ago) => {
                now_ms.saturating_sub(u64::try_from(ago.as_millis()).unwrap_or(u64::MAX))
            }
        }
    }
}

/// Reads a point in time: a date (`2026-11-14`), a date and time in UTC
/// (`2026-11-14T10:30:00Z`, the seconds may be left out, and a space may
/// stand for the `T`, as [`time`] prints it), or a duration, which means
/// that long ago (`2h`).
///
/// # Errors
///
/// A sentence for the user.
pub fn parse_moment(text: &str) -> Result<Moment, String> {
    if let Some(at) = parse_utc(text) {
        return Ok(Moment::At(at));
    }
    parse_duration(text).map(Moment::Ago).map_err(|_| {
        format!(
            "`{text}` is neither a time (2026-11-14, 2026-11-14T10:30:00Z) nor a duration ago (2h, 7d)"
        )
    })
}

/// Reads `YYYY-MM-DD` or `YYYY-MM-DDThh:mm[:ss]Z` as milliseconds since the
/// Unix epoch.
fn parse_utc(text: &str) -> Option<u64> {
    let (date, time) = match text.split_once(['T', 't', ' ']) {
        Some((date, time)) => (date, Some(time)),
        None => (text, None),
    };
    let mut parts = date.split('-');
    let year = number(parts.next()?, 4)?;
    let month = number(parts.next()?, 2)?;
    let day = number(parts.next()?, 2)?;
    if parts.next().is_some()
        || !(1970..=9999).contains(&year)
        || !(1..=12).contains(&month)
        || !(1..=days_in_month(year, month)).contains(&day)
    {
        return None;
    }
    let mut seconds = 0;
    if let Some(time) = time {
        let time = time.strip_suffix(['Z', 'z'])?;
        let mut parts = time.split(':');
        let hour = number(parts.next()?, 2)?;
        let minute = number(parts.next()?, 2)?;
        let second = match parts.next() {
            Some(second) => number(second, 2)?,
            None => 0,
        };
        if parts.next().is_some() || hour > 23 || minute > 59 || second > 59 {
            return None;
        }
        seconds = hour * 3600 + minute * 60 + second;
    }
    let days = days_from_civil(year, month, day);
    Some((days * 86_400 + seconds) * 1000)
}

/// Reads exactly `width` decimal digits.
fn number(text: &str, width: usize) -> Option<u64> {
    (text.len() == width && text.bytes().all(|byte| byte.is_ascii_digit()))
        .then(|| text.parse().ok())
        .flatten()
}

const fn is_leap(year: u64) -> bool {
    (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400)
}

const fn days_in_month(year: u64, month: u64) -> u64 {
    match month {
        4 | 6 | 9 | 11 => 30,
        2 if is_leap(year) => 29,
        2 => 28,
        _ => 31,
    }
}

/// The days from 1970-01-01 to a date of the Gregorian calendar, for years
/// from 1970 on.
const fn days_from_civil(year: u64, month: u64, day: u64) -> u64 {
    // The year begins in March, so that the leap day is its last day.
    let year = if month <= 2 { year - 1 } else { year };
    let era = year / 400;
    let year_of_era = year % 400;
    let month_from_march = if month > 2 { month - 3 } else { month + 9 };
    let day_of_year = (153 * month_from_march + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// The date of a day counted from 1970-01-01.
const fn civil_from_days(days: u64) -> (u64, u64, u64) {
    let shifted = days + 719_468;
    let era = shifted / 146_097;
    let day_of_era = shifted % 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_from_march = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_from_march + 2) / 5 + 1;
    let month = if month_from_march < 10 {
        month_from_march + 3
    } else {
        month_from_march - 9
    };
    let year = year_of_era + era * 400 + if month <= 2 { 1 } else { 0 };
    (year, month, day)
}

/// An instant as people read it, in UTC: `2026-11-14 10:30:00Z`. 0, which
/// the protocol uses for "never" and "not set", is `-`.
#[must_use]
pub fn time(unix_ms: u64) -> String {
    if unix_ms == 0 {
        return "-".to_owned();
    }
    let seconds = unix_ms / 1000;
    let (year, month, day) = civil_from_days(seconds / 86_400);
    let of_day = seconds % 86_400;
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02}Z",
        of_day / 3600,
        of_day % 3600 / 60,
        of_day % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_text_is_left_alone() {
        assert!(matches!(visible("Night Shift"), Cow::Borrowed(_)));
        assert_eq!(visible("Ünïcödé 名前 🎉"), "Ünïcödé 名前 🎉");
    }

    #[test]
    fn control_characters_are_made_visible() {
        assert_eq!(visible("a\nb\tc\r"), "a\\nb\\tc\\r");
        // An escape sequence that would clear a terminal.
        assert_eq!(visible("\u{1b}[2Jname"), "\\u{1b}[2Jname");
        assert_eq!(visible("bell\u{7}"), "bell\\u{7}");
        assert_eq!(visible("del\u{7f}"), "del\\u{7f}");
        // C1 controls.
        assert_eq!(visible("csi\u{9b}"), "csi\\u{9b}");
        // A backslash is doubled, so an escape cannot be forged.
        assert_eq!(visible("\\n"), "\\\\n");
    }

    #[test]
    fn direction_marks_and_widthless_characters_are_made_visible() {
        // "gpj.exe" that reads as "exe.jpg".
        assert_eq!(visible("photo\u{202e}gpj.exe"), "photo\\u{202e}gpj.exe");
        assert_eq!(visible("a\u{200f}b\u{200e}c"), "a\\u{200f}b\\u{200e}c");
        assert_eq!(visible("a\u{2066}b\u{2069}"), "a\\u{2066}b\\u{2069}");
        assert_eq!(visible("zero\u{200b}width"), "zero\\u{200b}width");
        assert_eq!(visible("\u{feff}bom"), "\\u{feff}bom");
        assert_eq!(visible("line\u{2028}sep"), "line\\u{2028}sep");
        assert_eq!(visible("tag\u{e0041}"), "tag\\u{e0041}");
        // Right-to-left text itself is text.
        assert_eq!(visible("שלום"), "שלום");
    }

    #[test]
    fn durations_are_read() {
        let seconds = |text: &str| parse_duration(text).map(|duration| duration.as_secs());
        assert_eq!(seconds("90"), Ok(90));
        assert_eq!(seconds("0"), Ok(0));
        assert_eq!(seconds("90s"), Ok(90));
        assert_eq!(seconds("10m"), Ok(600));
        assert_eq!(seconds("2h"), Ok(7200));
        assert_eq!(seconds("7d"), Ok(604_800));
        assert_eq!(seconds("1w"), Ok(604_800));
        assert_eq!(seconds("1h30m"), Ok(5400));
        assert_eq!(seconds("1H"), Ok(3600));
        for bad in [
            "", "h", "1x", "-5", "1.5h", "1h30", "ten", " 5", "5 m", "１０",
        ] {
            assert!(seconds(bad).is_err(), "{bad}");
        }
        // Out of range: more seconds than 32 bits hold, and an overflow.
        assert!(seconds("4294967296").is_err());
        assert!(seconds("99999999999999999999w").is_err());
        assert!(seconds("9999999999999999w").is_err());
        assert_eq!(parse_seconds("4294967295"), Ok(u32::MAX));
    }

    #[test]
    fn durations_are_written() {
        assert_eq!(duration(0), "0s");
        assert_eq!(duration(45), "45s");
        assert_eq!(duration(5400), "1h30m");
        assert_eq!(duration(604_800), "1w");
        assert_eq!(duration(694_861), "1w1d1h1m1s");
        for seconds in [1, 59, 60, 3599, 86_400, 2_419_200, 123_456_789] {
            assert_eq!(
                parse_duration(&duration(seconds)).map(|read| read.as_secs()),
                Ok(seconds)
            );
        }
    }

    #[test]
    fn instants_are_written_in_utc() {
        assert_eq!(time(0), "-");
        assert_eq!(time(1000), "1970-01-01 00:00:01Z");
        assert_eq!(time(951_782_400_000), "2000-02-29 00:00:00Z");
        assert_eq!(time(1_767_225_600_000), "2026-01-01 00:00:00Z");
        assert_eq!(time(1_794_652_205_999), "2026-11-14 10:30:05Z");
        assert_eq!(time(4_102_444_799_000), "2099-12-31 23:59:59Z");
    }

    #[test]
    fn moments_are_read() {
        assert_eq!(
            parse_moment("2026-01-01"),
            Ok(Moment::At(1_767_225_600_000))
        );
        assert_eq!(
            parse_moment("2026-11-14T10:30:05Z"),
            Ok(Moment::At(1_794_652_205_000))
        );
        assert_eq!(
            parse_moment("2026-11-14T10:30Z"),
            Ok(Moment::At(1_794_652_200_000))
        );
        assert_eq!(parse_moment("2000-02-29"), Ok(Moment::At(951_782_400_000)));
        // A time copied from the output of another command.
        assert_eq!(
            parse_moment(&time(951_782_400_000)),
            Ok(Moment::At(951_782_400_000))
        );
        assert_eq!(
            parse_moment("2h"),
            Ok(Moment::Ago(Duration::from_secs(7200)))
        );
        for bad in [
            "2026-02-30",
            "2025-02-29",
            "2026-13-01",
            "2026-11-14T10:30:05",
            "2026-11-14T24:00:00Z",
            "2026-11-14T10:30:05+01:00",
            "1969-12-31",
            "yesterday",
            "",
        ] {
            assert!(parse_moment(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_moment_resolves_against_the_clock() {
        assert_eq!(Moment::At(5).resolve(100), 5);
        assert_eq!(Moment::Ago(Duration::from_secs(2)).resolve(10_000), 8000);
        assert_eq!(Moment::Ago(Duration::from_secs(20)).resolve(10_000), 0);
    }

    #[test]
    fn dates_round_trip() {
        for days in [
            0, 1, 58, 59, 60, 365, 366, 11_016, 20_454, 47_481, 2_932_896,
        ] {
            let (year, month, day) = civil_from_days(days);
            assert_eq!(days_from_civil(year, month, day), days);
        }
    }
}
