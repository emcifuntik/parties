//! The time zone of the phone: `NSTimeZone`.

use objc2::rc::autoreleasepool;
use objc2_foundation::{NSDate, NSTimeZone};
use parties_phone::zone::{Zone, ZoneOfPhone};

/// The zone the clock of the phone shows.
pub(super) struct PhoneZone;

impl ZoneOfPhone for PhoneZone {
    fn offset_seconds(&self, unix_ms: i64) -> Option<i32> {
        autoreleasepool(|_| {
            let date = NSDate::dateWithTimeIntervalSince1970(unix_ms as f64 / 1000.0);
            let seconds = NSTimeZone::systemTimeZone().secondsFromGMTForDate(&date);
            i32::try_from(seconds).ok()
        })
    }
}

/// The phone may have another zone now. Foundation keeps the one it was asked
/// for first until it is told to forget it.
pub(super) fn changed(zone: &Zone) {
    NSTimeZone::resetSystemTimeZone();
    zone.changed();
}
