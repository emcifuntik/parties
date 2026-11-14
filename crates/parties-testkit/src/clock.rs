//! The clock of the test kit, and a sleep that is as fine as the kit needs.
//!
//! Every peer of a test lives in one process, so one monotonic clock serves
//! them all: a publisher writes [`now_us`] into a frame, and a viewer
//! subtracts it from its own reading to get the delay. The logic the kit
//! drives (`parties-media`, the relay's link model) never reads a clock
//! itself: it takes the reading as an argument.
//!
//! # Why the kit does not sleep on the async runtime's timer
//!
//! On Windows the timer of the async runtime wakes with the granularity of
//! the system timer, 15.6 ms unless the process raises it, which this crate
//! cannot do without `unsafe`. A publisher that paces 60 frames a second
//! with it sends them in pairs, and a relay that waits on it releases
//! packets in clumps: the test would measure the timer, not the transport.
//! [`sleep_until_us`] is served by one thread that sleeps on the operating
//! system's high-resolution timer instead, in steps of [`TIMER_STEP`].

use core::time::Duration;
use std::collections::BinaryHeap;
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::Instant;

use tokio::sync::oneshot;

/// How often the timer thread looks for sleeps that are due. The operating
/// system rounds a sleep this short up to about half a millisecond, which is
/// the precision of [`sleep_until_us`].
pub const TIMER_STEP: Duration = Duration::from_micros(250);

/// How many sleeps may be pending at once. One more waits on the
/// runtime's timer instead: a bound, not something a test reaches (a peer
/// has a handful of timers).
pub const MAX_PENDING_SLEEPS: usize = 4096;

static EPOCH: OnceLock<Instant> = OnceLock::new();

/// The reading of the kit's monotonic clock, in microseconds since the
/// first reading in this process.
#[must_use]
pub fn now_us() -> i64 {
    let epoch = *EPOCH.get_or_init(Instant::now);
    i64::try_from(epoch.elapsed().as_micros()).unwrap_or(i64::MAX)
}

/// A sleep that waits for its time.
struct Pending {
    due_us: i64,
    wake: oneshot::Sender<()>,
}

impl PartialEq for Pending {
    fn eq(&self, other: &Self) -> bool {
        self.due_us == other.due_us
    }
}

impl Eq for Pending {}

impl PartialOrd for Pending {
    fn partial_cmp(&self, other: &Self) -> Option<core::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Pending {
    /// Reversed: the heap gives the earliest sleep first.
    fn cmp(&self, other: &Self) -> core::cmp::Ordering {
        other.due_us.cmp(&self.due_us)
    }
}

/// The sleeps that are pending, earliest first. `None` when the timer
/// thread could not be started: sleeps then fall back to the runtime's
/// timer, which is coarser but never hangs a test.
static SLEEPS: OnceLock<Option<Mutex<BinaryHeap<Pending>>>> = OnceLock::new();

/// The pending sleeps; the first call starts the timer thread.
fn sleeps() -> Option<&'static Mutex<BinaryHeap<Pending>>> {
    SLEEPS
        .get_or_init(|| {
            std::thread::Builder::new()
                .name("testkit-timer".to_owned())
                .spawn(timer_thread)
                .ok()
                .map(|_| Mutex::new(BinaryHeap::new()))
        })
        .as_ref()
}

/// Wakes every sleep that is due, forever. The thread ends with the
/// process.
fn timer_thread() {
    loop {
        std::thread::sleep(TIMER_STEP);
        let now = now_us();
        let Some(Some(sleeps)) = SLEEPS.get() else {
            continue;
        };
        let mut due = Vec::new();
        {
            let mut sleeps = sleeps.lock().unwrap_or_else(PoisonError::into_inner);
            while sleeps.peek().is_some_and(|next| next.due_us <= now) {
                if let Some(next) = sleeps.pop() {
                    due.push(next.wake);
                }
            }
        }
        for wake in due {
            // The sleeper may be gone: nothing to wake then.
            let _ = wake.send(());
        }
    }
}

/// Waits until [`now_us`] reads `due_us`, to about half a millisecond. It
/// returns at once when that time has passed.
pub async fn sleep_until_us(due_us: i64) {
    let now = now_us();
    if due_us <= now {
        return;
    }
    let (wake, woken) = oneshot::channel();
    let queued = sleeps().is_some_and(|sleeps| {
        let mut sleeps = sleeps.lock().unwrap_or_else(PoisonError::into_inner);
        if sleeps.len() >= MAX_PENDING_SLEEPS {
            return false;
        }
        sleeps.push(Pending { due_us, wake });
        true
    });
    if queued {
        // An error means the timer thread is gone, which ends the wait too.
        let _ = woken.await;
    } else {
        let micros = u64::try_from(due_us.saturating_sub(now)).unwrap_or(0);
        tokio::time::sleep(Duration::from_micros(micros)).await;
    }
}

/// Waits for `duration`, to about half a millisecond.
pub async fn sleep(duration: Duration) {
    let micros = i64::try_from(duration.as_micros()).unwrap_or(i64::MAX);
    sleep_until_us(now_us().saturating_add(micros)).await;
}
