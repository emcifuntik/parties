//! The hand-offs between the pipelines' threads.
//!
//! Only two shapes are used (`02-target-architecture.md` section 6): a
//! "latest wins" slot of one value, and bounded queues. Both are a mutex
//! held for a pointer move and a condition variable; no thread ever waits
//! for another's work while holding one. The reader outside the pipelines,
//! which is no thread of theirs, is woken by
//! [`WaitingReader`](crate::WaitingReader).

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;

/// Threads of this crate that are running now, in the whole process.
static LIVE_THREADS: AtomicUsize = AtomicUsize::new(0);

/// How many threads the pipelines of this process are running now. Zero
/// once every pipeline is stopped: what a leak test asserts.
#[must_use]
pub fn live_threads() -> usize {
    LIVE_THREADS.load(Ordering::Acquire)
}

/// Counts a running thread until it is dropped, at the thread's exit.
struct LiveThread;

impl Drop for LiveThread {
    fn drop(&mut self) {
        LIVE_THREADS.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Spawns a named thread that [`live_threads`] counts.
pub(crate) fn spawn_counted<F>(name: &str, body: F) -> std::io::Result<JoinHandle<()>>
where
    F: FnOnce() + Send + 'static,
{
    LIVE_THREADS.fetch_add(1, Ordering::AcqRel);
    let guard = LiveThread;
    let spawned = std::thread::Builder::new()
        .name(name.to_owned())
        .spawn(move || {
            let _guard = guard;
            body();
        });
    // On a failed spawn the closure, and the guard in it, is dropped here,
    // which takes the count back.
    spawned
}

/// Locks `mutex`, taking the value of a poisoned one: every value guarded
/// here stays consistent between two statements, so a panic elsewhere
/// cannot leave it half-written.
pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A slot that holds the newest value: putting replaces what the taker has
/// not taken yet, and says so. Bounded at one value.
#[derive(Debug)]
pub(crate) struct LatestSlot<T> {
    state: Mutex<SlotState<T>>,
    ready: Condvar,
}

#[derive(Debug)]
struct SlotState<T> {
    value: Option<T>,
    closed: bool,
    /// A taker should wake without a value, once.
    nudged: bool,
}

impl<T> SlotState<T> {
    const fn idle(&self) -> bool {
        self.value.is_none() && !self.closed && !self.nudged
    }
}

impl<T> LatestSlot<T> {
    pub(crate) const fn new() -> Self {
        Self {
            state: Mutex::new(SlotState {
                value: None,
                closed: false,
                nudged: false,
            }),
            ready: Condvar::new(),
        }
    }

    /// Puts `value`, never waiting. Returns the value it replaced.
    pub(crate) fn put(&self, value: T) -> Option<T> {
        let replaced = {
            let mut state = lock(&self.state);
            state.value.replace(value)
        };
        self.ready.notify_one();
        replaced
    }

    /// Takes the value, waiting up to `timeout` for one. `None` after the
    /// timeout, or at once when the slot is closed.
    pub(crate) fn take(&self, timeout: Duration) -> Option<T> {
        let mut state = lock(&self.state);
        if state.idle() {
            state = self
                .ready
                .wait_timeout_while(state, timeout, |state| state.idle())
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        state.nudged = false;
        state.value.take()
    }

    /// Closes the slot: a waiting taker wakes. What it holds stays until
    /// taken or dropped with the slot.
    pub(crate) fn close(&self) {
        lock(&self.state).closed = true;
        self.ready.notify_all();
    }

    /// Wakes a waiting taker without a value (to look at its flags).
    pub(crate) fn wake(&self) {
        lock(&self.state).nudged = true;
        self.ready.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn the_slot_keeps_the_newest_value() {
        let slot = LatestSlot::new();
        assert_eq!(slot.put(1), None);
        assert_eq!(slot.put(2), Some(1));
        assert_eq!(slot.take(Duration::ZERO), Some(2));
        assert_eq!(slot.take(Duration::from_millis(1)), None);
    }

    #[test]
    fn wake_and_close_release_a_waiting_taker() {
        let slot = Arc::new(LatestSlot::<u32>::new());
        let taker = {
            let slot = Arc::clone(&slot);
            std::thread::spawn(move || slot.take(Duration::from_secs(30)))
        };
        std::thread::sleep(Duration::from_millis(20));
        slot.wake();
        assert_eq!(taker.join().unwrap(), None);

        let taker = {
            let slot = Arc::clone(&slot);
            std::thread::spawn(move || {
                let first = slot.take(Duration::from_secs(30));
                let second = slot.take(Duration::from_secs(30));
                (first, second)
            })
        };
        std::thread::sleep(Duration::from_millis(20));
        slot.put(7);
        std::thread::sleep(Duration::from_millis(20));
        slot.close();
        assert_eq!(taker.join().unwrap(), (Some(7), None));
    }
}
