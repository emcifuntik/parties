//! What the worker publishes.

use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

use crate::level::InputLevel;

/// What the worker publishes for anyone to read: only atomics.
#[derive(Debug, Default)]
pub struct WorkerShared {
    pub(super) input_level: AtomicU32,
    pub(super) transmitting: AtomicBool,
    pub(super) echo_active: AtomicBool,
    pub(super) steps: AtomicU64,
    pub(super) capture_blocks: AtomicU64,
    pub(super) playback_blocks: AtomicU64,
    pub(super) packets_sent: AtomicU64,
    pub(super) test_sound: AtomicBool,
}

impl WorkerShared {
    /// The level of the microphone after suppression and automatic gain:
    /// the root mean square of the last 10 ms block. For the meter of the
    /// settings page; see
    /// [`InputLevel`].
    #[must_use]
    pub fn input_level(&self) -> InputLevel {
        InputLevel {
            rms: f32::from_bits(self.input_level.load(Ordering::Relaxed)),
        }
    }

    /// Whether the microphone is being sent.
    #[must_use]
    pub fn transmitting(&self) -> bool {
        self.transmitting.load(Ordering::Relaxed)
    }

    /// Whether an echo canceller runs: echo cancellation is on and there
    /// is a canceller to do it. `false` with the switch on means that the
    /// crate was built without one.
    #[must_use]
    pub fn echo_active(&self) -> bool {
        self.echo_active.load(Ordering::Relaxed)
    }

    /// Steps the worker has made.
    #[must_use]
    pub fn steps(&self) -> u64 {
        self.steps.load(Ordering::Relaxed)
    }

    /// 10 ms blocks of the microphone processed.
    #[must_use]
    pub fn capture_blocks(&self) -> u64 {
        self.capture_blocks.load(Ordering::Relaxed)
    }

    /// 10 ms blocks rendered for the speakers.
    #[must_use]
    pub fn playback_blocks(&self) -> u64 {
        self.playback_blocks.load(Ordering::Relaxed)
    }

    /// Packets handed to the network queue.
    #[must_use]
    pub fn packets_sent(&self) -> u64 {
        self.packets_sent.load(Ordering::Relaxed)
    }

    /// Whether the test sound plays ([`Command::PlayTestSound`]): from the
    /// step that took the command to the step that rendered its last
    /// sample. Without a playback stream nothing renders, and it stays
    /// set.
    #[must_use]
    pub fn test_sound_playing(&self) -> bool {
        self.test_sound.load(Ordering::Relaxed)
    }
}
