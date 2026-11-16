//! The life of a capture, and what wakes its thread: pure.
//!
//! ```text
//! Starting --started--> Running --ended(reason)--> Ended(reason)
//!     \                    |                            |
//!      +-----stopped-------+----------stopped-----------+--> Stopped
//! ```
//!
//! - **Starting**: the device is being opened. [`start`](super::start)
//!   returns only when this is over, so an owner never sees it.
//! - **Running**: the capture thread reads the device.
//! - **Ended**: the capture stopped by itself, for the [`EndReason`] the
//!   state carries. The thread has left the device and is about to finish;
//!   the handle is still to be dropped.
//! - **Stopped**: the owner stopped it. Final: nothing follows.
//!
//! Two threads move the state: the capture thread (started, ended) and the
//! owner (stopped). [`Lifecycle`] holds it in one atomic word and makes each
//! move with a compare-and-swap, so that exactly one of "ended" and
//! "stopped" wins when both happen at once, and the event for "ended" is
//! sent at most once and never after a stop that won.

use core::sync::atomic::{AtomicU64, Ordering};

/// `AUDCLNT_E_DEVICE_INVALIDATED`: the device is gone, or the audio
/// service gave its endpoint up.
pub const AUDCLNT_E_DEVICE_INVALIDATED: i32 = 0x8889_0004_u32 as i32;

/// `AUDCLNT_E_SERVICE_NOT_RUNNING`: the audio service is not running.
pub const AUDCLNT_E_SERVICE_NOT_RUNNING: i32 = 0x8889_0010_u32 as i32;

/// `AUDCLNT_E_RESOURCES_INVALIDATED`: the stream's resources were taken
/// away (the session was disconnected, the service restarted).
pub const AUDCLNT_E_RESOURCES_INVALIDATED: i32 = 0x8889_0026_u32 as i32;

/// Why a capture ended by itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum EndReason {
    /// The process whose tree was captured exited.
    TargetExited,
    /// The audio service took the stream away: it restarted, or the device
    /// behind it was invalidated. Starting again may work.
    DeviceLost {
        /// What the device answered.
        hresult: i32,
    },
    /// Reading failed for another reason.
    Failed {
        /// What the device answered.
        hresult: i32,
    },
}

impl EndReason {
    /// The reason behind a failed read of the device.
    #[must_use]
    pub const fn from_hresult(hresult: i32) -> Self {
        match hresult {
            AUDCLNT_E_DEVICE_INVALIDATED
            | AUDCLNT_E_SERVICE_NOT_RUNNING
            | AUDCLNT_E_RESOURCES_INVALIDATED => Self::DeviceLost { hresult },
            _ => Self::Failed { hresult },
        }
    }
}

/// Where a capture is in its life.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CaptureState {
    /// The device is being opened.
    Starting,
    /// The capture thread reads the device.
    Running,
    /// The capture stopped by itself.
    Ended(EndReason),
    /// The owner stopped it.
    Stopped,
}

/// What moves a capture from one state to the next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transition {
    /// The device is open and the thread reads it.
    Started,
    /// The capture cannot go on.
    Ended(EndReason),
    /// The owner stops the capture.
    Stopped,
}

impl CaptureState {
    /// The state after `transition`, or `None` when the transition does not
    /// apply in this state: a capture starts once, ends only while it runs,
    /// and stays stopped.
    #[must_use]
    pub const fn after(self, transition: Transition) -> Option<Self> {
        match (self, transition) {
            (Self::Starting, Transition::Started) => Some(Self::Running),
            (Self::Running, Transition::Ended(reason)) => Some(Self::Ended(reason)),
            (Self::Starting | Self::Running | Self::Ended(_), Transition::Stopped) => {
                Some(Self::Stopped)
            }
            _ => None,
        }
    }

    /// Whether the capture thread still reads the device, or is about to.
    #[must_use]
    pub const fn is_live(self) -> bool {
        matches!(self, Self::Starting | Self::Running)
    }

    const fn pack(self) -> u64 {
        const fn word(tag: u64, hresult: i32) -> u64 {
            (tag << 32) | (hresult as u32 as u64)
        }
        match self {
            Self::Starting => word(0, 0),
            Self::Running => word(1, 0),
            Self::Ended(EndReason::TargetExited) => word(2, 0),
            Self::Ended(EndReason::DeviceLost { hresult }) => word(3, hresult),
            Self::Ended(EndReason::Failed { hresult }) => word(4, hresult),
            Self::Stopped => word(5, 0),
        }
    }

    const fn unpack(word: u64) -> Self {
        let hresult = word as u32 as i32;
        match word >> 32 {
            0 => Self::Starting,
            1 => Self::Running,
            2 => Self::Ended(EndReason::TargetExited),
            3 => Self::Ended(EndReason::DeviceLost { hresult }),
            4 => Self::Ended(EndReason::Failed { hresult }),
            // Only `pack` writes the word, so nothing else is ever read.
            _ => Self::Stopped,
        }
    }
}

/// The state of one capture, shared by its thread and its owner without a
/// lock.
#[derive(Debug)]
pub struct Lifecycle(AtomicU64);

impl Lifecycle {
    /// A capture that is starting.
    #[must_use]
    pub const fn new() -> Self {
        Self(AtomicU64::new(CaptureState::Starting.pack()))
    }

    /// The state now.
    #[must_use]
    pub fn state(&self) -> CaptureState {
        CaptureState::unpack(self.0.load(Ordering::Acquire))
    }

    /// Makes `transition` if it applies. `true` when this call made it:
    /// when several threads try transitions at once, each transition that
    /// returns `true` happened, in some order, and the others did not.
    pub fn apply(&self, transition: Transition) -> bool {
        self.0
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |word| {
                CaptureState::unpack(word)
                    .after(transition)
                    .map(CaptureState::pack)
            })
            .is_ok()
    }
}

impl Default for Lifecycle {
    fn default() -> Self {
        Self::new()
    }
}

/// `WAIT_OBJECT_0`: the first handle of the list is signalled.
const WAIT_OBJECT_0: u32 = 0;

/// `WAIT_TIMEOUT`: no handle was signalled in time.
const WAIT_TIMEOUT: u32 = 258;

/// What woke the capture thread from its wait.
///
/// The thread waits on a list of handles in this order: the owner's stop
/// event, the target process when there is one to watch, the event the
/// device signals when a packet is ready. The system reports the first
/// signalled handle of the list, so a stop wins over everything, and the
/// exit of the target wins over sound that is still queued.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wake {
    /// The owner asked for the stop.
    Stop,
    /// The target process exited.
    TargetExited,
    /// The device has a packet.
    Audio,
    /// Nothing happened for the length of the wait.
    Timeout,
    /// The wait itself failed.
    Failed,
}

impl Wake {
    /// Reads the result of `WaitForMultipleObjects` on the list above.
    /// `watching_target` tells whether the target process is in the list.
    #[must_use]
    pub const fn from_wait(result: u32, watching_target: bool) -> Self {
        match (result, watching_target) {
            (WAIT_OBJECT_0, _) => Self::Stop,
            (1, true) => Self::TargetExited,
            (1, false) | (2, true) => Self::Audio,
            (WAIT_TIMEOUT, _) => Self::Timeout,
            // An abandoned mutex cannot be reported for events and a
            // process, and an index beyond the list cannot be either.
            _ => Self::Failed,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOST: EndReason = EndReason::DeviceLost {
        hresult: AUDCLNT_E_DEVICE_INVALIDATED,
    };

    #[test]
    fn a_capture_starts_runs_ends_and_is_stopped() {
        let state = CaptureState::Starting;
        let state = state.after(Transition::Started).expect("starts");
        assert_eq!(state, CaptureState::Running);
        let state = state.after(Transition::Ended(LOST)).expect("ends");
        assert_eq!(state, CaptureState::Ended(LOST));
        let state = state.after(Transition::Stopped).expect("stops");
        assert_eq!(state, CaptureState::Stopped);
    }

    #[test]
    fn transitions_that_do_not_apply_are_refused() {
        // It starts once.
        assert_eq!(CaptureState::Running.after(Transition::Started), None);
        assert_eq!(CaptureState::Stopped.after(Transition::Started), None);
        assert_eq!(CaptureState::Ended(LOST).after(Transition::Started), None);
        // It ends only while it runs, and keeps its first reason.
        assert_eq!(CaptureState::Starting.after(Transition::Ended(LOST)), None);
        assert_eq!(CaptureState::Stopped.after(Transition::Ended(LOST)), None);
        assert_eq!(
            CaptureState::Ended(LOST).after(Transition::Ended(EndReason::TargetExited)),
            None
        );
        // Stopped is final.
        assert_eq!(CaptureState::Stopped.after(Transition::Stopped), None);
        // A capture can be stopped before it ever ran.
        assert_eq!(
            CaptureState::Starting.after(Transition::Stopped),
            Some(CaptureState::Stopped)
        );
    }

    #[test]
    fn only_starting_and_running_are_live() {
        assert!(CaptureState::Starting.is_live());
        assert!(CaptureState::Running.is_live());
        assert!(!CaptureState::Ended(LOST).is_live());
        assert!(!CaptureState::Stopped.is_live());
    }

    #[test]
    fn every_state_survives_the_atomic_word() {
        let states = [
            CaptureState::Starting,
            CaptureState::Running,
            CaptureState::Ended(EndReason::TargetExited),
            CaptureState::Ended(LOST),
            CaptureState::Ended(EndReason::Failed { hresult: -1 }),
            CaptureState::Ended(EndReason::Failed { hresult: i32::MIN }),
            CaptureState::Ended(EndReason::Failed { hresult: 0 }),
            CaptureState::Stopped,
        ];
        for state in states {
            assert_eq!(CaptureState::unpack(state.pack()), state);
        }
    }

    #[test]
    fn the_lifecycle_reports_who_made_a_transition() {
        let lifecycle = Lifecycle::new();
        assert_eq!(lifecycle.state(), CaptureState::Starting);
        assert!(!lifecycle.apply(Transition::Ended(LOST)));
        assert!(lifecycle.apply(Transition::Started));
        assert!(!lifecycle.apply(Transition::Started));
        assert!(lifecycle.apply(Transition::Ended(LOST)));
        assert!(!lifecycle.apply(Transition::Ended(EndReason::TargetExited)));
        assert_eq!(lifecycle.state(), CaptureState::Ended(LOST));
        assert!(lifecycle.apply(Transition::Stopped));
        assert!(!lifecycle.apply(Transition::Stopped));
        assert_eq!(lifecycle.state(), CaptureState::Stopped);
    }

    #[test]
    fn an_end_and_a_stop_at_once_have_one_winner_first() {
        // The capture thread ends while the owner stops: whichever comes
        // first, the stop always happens, and the end only if it was first.
        for _ in 0..200 {
            let lifecycle = std::sync::Arc::new(Lifecycle::new());
            assert!(lifecycle.apply(Transition::Started));
            let ender = {
                let lifecycle = std::sync::Arc::clone(&lifecycle);
                std::thread::spawn(move || lifecycle.apply(Transition::Ended(LOST)))
            };
            let stopped = lifecycle.apply(Transition::Stopped);
            let ended = ender.join().expect("the thread ends");
            assert!(stopped, "a stop applies in every state but stopped");
            assert_eq!(lifecycle.state(), CaptureState::Stopped);
            // Nothing to assert on `ended` but that it is one of the two
            // orders; after a stop that came first it must be false.
            let _ = ended;
            assert!(!lifecycle.apply(Transition::Ended(LOST)));
        }
    }

    #[test]
    fn device_errors_are_told_from_other_failures() {
        for hresult in [
            AUDCLNT_E_DEVICE_INVALIDATED,
            AUDCLNT_E_SERVICE_NOT_RUNNING,
            AUDCLNT_E_RESOURCES_INVALIDATED,
        ] {
            assert_eq!(
                EndReason::from_hresult(hresult),
                EndReason::DeviceLost { hresult }
            );
        }
        // `E_FAIL`.
        let hresult = 0x8000_4005_u32 as i32;
        assert_eq!(
            EndReason::from_hresult(hresult),
            EndReason::Failed { hresult }
        );
    }

    #[test]
    fn the_wait_result_is_read_by_the_order_of_the_list() {
        // Without a target: stop, audio.
        assert_eq!(Wake::from_wait(0, false), Wake::Stop);
        assert_eq!(Wake::from_wait(1, false), Wake::Audio);
        assert_eq!(Wake::from_wait(2, false), Wake::Failed);
        // With a target: stop, target, audio.
        assert_eq!(Wake::from_wait(0, true), Wake::Stop);
        assert_eq!(Wake::from_wait(1, true), Wake::TargetExited);
        assert_eq!(Wake::from_wait(2, true), Wake::Audio);
        assert_eq!(Wake::from_wait(3, true), Wake::Failed);
        for watching in [false, true] {
            assert_eq!(Wake::from_wait(258, watching), Wake::Timeout);
            // `WAIT_FAILED` and `WAIT_ABANDONED_0`.
            assert_eq!(Wake::from_wait(u32::MAX, watching), Wake::Failed);
            assert_eq!(Wake::from_wait(0x80, watching), Wake::Failed);
        }
    }
}
