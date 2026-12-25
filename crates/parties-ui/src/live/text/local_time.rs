//! The user's wall clock at an instant: the one place that knows their time
//! zone.

use std::sync::{Arc, PoisonError, RwLock};

use super::{DAY, HOUR, MINUTE, SECOND};

/// How far the user's clock is ahead of UTC at an instant: from
/// milliseconds since the Unix epoch to seconds east of UTC. It is asked
/// for the instant a date is made of, so that a date of last winter is
/// shown in last winter's time.
pub type LocalOffset = Arc<dyn Fn(i64) -> i32 + Send + Sync>;

/// The time zone of the user, as the shell gave it. One for the process:
/// it is a fact about the machine, not about a window.
static LOCAL_OFFSET: RwLock<Option<LocalOffset>> = RwLock::new(None);

/// The largest offset a time zone has, with room: fourteen hours and then
/// some. An answer outside it is not an offset.
const MAX_OFFSET_SECONDS: i32 = 18 * 60 * 60;

/// Gives the dates of this module the user's time zone, or takes it away
/// again (`None`: UTC). The platform shell calls it before the window
/// opens; nothing else reads the system's time zone.
pub fn set_local_offset(offset: Option<LocalOffset>) {
    *LOCAL_OFFSET.write().unwrap_or_else(PoisonError::into_inner) = offset;
}

/// The instant moved by the user's offset: read as UTC, it is the user's
/// wall clock.
pub(super) fn local(unix_ms: i64) -> i64 {
    let offset = LOCAL_OFFSET
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    let seconds = offset.map_or(0, |offset| {
        offset(unix_ms).clamp(-MAX_OFFSET_SECONDS, MAX_OFFSET_SECONDS)
    });
    unix_ms.saturating_add(i64::from(seconds) * SECOND)
}

/// The year, the month and the day of an instant on the user's calendar.
pub(in crate::live) fn local_date(unix_ms: i64) -> (i64, u32, u32) {
    civil(local(unix_ms).div_euclid(DAY))
}

/// The hour, the minute and the second of an instant on the user's clock.
pub(in crate::live) fn local_time(unix_ms: i64) -> (i64, i64, i64) {
    let in_day = local(unix_ms).rem_euclid(DAY);
    (
        in_day / HOUR,
        in_day % HOUR / MINUTE,
        in_day % MINUTE / SECOND,
    )
}

/// A day of the proleptic Gregorian calendar, from days since 1970-01-01.
fn civil(days: i64) -> (i64, u32, u32) {
    // Howard Hinnant's `civil_from_days`.
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month as u32, day as u32)
}
