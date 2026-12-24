//! The time zone of the phone, for the dates and times in the window.
//!
//! The window asks for the moment a date is made of, for each date and with
//! every turn of its feed. The system is asked once for the moments of a
//! quarter of an hour: no zone changes its offset within one.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use parties_ui::live::{LiveCore, text};
use tokio::sync::Notify;

const QUARTER_MS: i64 = 15 * 60 * 1000;

/// How many quarters of an hour are remembered: more than the messages and
/// members a window shows at once have.
const MAX_KNOWN: usize = 1024;

/// The clock of the phone, as the system has it.
pub trait ZoneOfPhone: Send + Sync {
    /// How far it is ahead of UTC at `unix_ms`, in seconds. `None` when the
    /// system does not say.
    fn offset_seconds(&self, unix_ms: i64) -> Option<i32>;
}

/// The time zone, and what the system said of it.
pub struct Zone {
    phone: Arc<dyn ZoneOfPhone>,
    /// The offsets, by the quarter of an hour since 1970.
    known: Mutex<BTreeMap<i64, i32>>,
    other: Notify,
}

impl Zone {
    #[must_use]
    pub fn new(phone: Arc<dyn ZoneOfPhone>) -> Self {
        Self {
            phone,
            known: Mutex::default(),
            other: Notify::new(),
        }
    }

    fn known(&self) -> MutexGuard<'_, BTreeMap<i64, i32>> {
        self.known.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// How far the clock of the phone is ahead of UTC at `unix_ms`, in
    /// seconds; UTC where the system does not say.
    fn offset(&self, unix_ms: i64) -> i32 {
        let quarter = unix_ms.div_euclid(QUARTER_MS);
        // Held while the phone is asked: [`Self::changed`] forgets what was
        // said of the zone before.
        let mut known = self.known();
        if let Some(offset) = known.get(&quarter) {
            return *offset;
        }
        let offset = self.phone.offset_seconds(unix_ms).unwrap_or(0);
        if known.len() == MAX_KNOWN {
            known.clear();
        }
        known.insert(quarter, offset);
        offset
    }

    /// The phone has another time zone.
    pub fn changed(&self) {
        self.known().clear();
        self.other.notify_one();
    }

    /// Gives the texts of this process the time zone of the phone.
    pub(crate) fn install(self: &Arc<Self>) {
        let zone = Arc::clone(self);
        text::set_local_offset(Some(Arc::new(move |unix_ms| zone.offset(unix_ms))));
    }
}

/// Has the dates written again each time the zone changed, until it is
/// aborted.
pub(crate) async fn follow(zone: Arc<Zone>, core: Arc<LiveCore>) {
    loop {
        zone.other.notified().await;
        core.time_zone_changed();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicI32, AtomicU32, Ordering};

    use super::*;

    /// A phone an hour ahead in winter and two in summer, which begins at 0.
    #[derive(Default)]
    struct Phone {
        asked: AtomicU32,
        east: AtomicI32,
    }

    impl ZoneOfPhone for Phone {
        fn offset_seconds(&self, unix_ms: i64) -> Option<i32> {
            self.asked.fetch_add(1, Ordering::Relaxed);
            let hours = self.east.load(Ordering::Relaxed) + if unix_ms < 0 { 1 } else { 2 };
            (unix_ms != i64::MAX).then_some(hours * 3600)
        }
    }

    #[test]
    fn a_moment_has_the_offset_of_its_own_time_of_the_year() {
        let phone = Arc::new(Phone::default());
        let zone = Zone::new(phone.clone());
        assert_eq!(zone.offset(-1), 3600);
        assert_eq!(zone.offset(0), 7200);
        assert_eq!(zone.offset(QUARTER_MS - 1), 7200);
        assert_eq!(phone.asked.load(Ordering::Relaxed), 2);
        assert_eq!(zone.offset(i64::MAX), 0, "the phone does not know");
    }

    #[test]
    fn nothing_of_the_zone_before_is_left_after_a_change() {
        let phone = Arc::new(Phone::default());
        let zone = Zone::new(phone.clone());
        assert_eq!(zone.offset(0), 7200);
        phone.east.store(3, Ordering::Relaxed);
        zone.changed();
        assert_eq!(zone.offset(0), 5 * 3600);
    }

    #[test]
    fn no_more_is_remembered_than_there_is_room_for() {
        let zone = Zone::new(Arc::new(Phone::default()));
        for quarter in 0..3 * MAX_KNOWN as i64 {
            zone.offset(quarter * QUARTER_MS);
            assert!(zone.known().len() <= MAX_KNOWN);
        }
    }
}
