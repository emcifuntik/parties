//! The seam for the sound of a shared screen or window.
//!
//! A screen share carries the sound of what is shared as a second audio
//! track (`VOICE2` of the C++ client: loopback capture of the system mix, or
//! of one process tree for a window share). The capture itself is audio
//! work, not video: WASAPI process loopback
//! (`ActivateAudioInterfaceAsync` with
//! `AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK`), the resampler, the Opus
//! encoder and the jitter buffer belong with the audio crate and its
//! threads. **It is not implemented here.**
//!
//! What lives here is only the contract between a share and its sound, so
//! that the engine starts and stops both together: when a send pipeline
//! starts a screen or window share, the engine asks a
//! [`StreamAudioProvider`] for the matching [`StreamAudioCapture`], and
//! stops it with the share.

use thiserror::Error;

/// What sound goes with a share.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StreamAudioScope {
    /// The whole system mix, except this process (a screen share).
    System,
    /// The process tree of the shared window (a window share).
    ProcessTree {
        /// The id of the process that owns the shared window.
        process_id: u32,
    },
}

/// Why the sound of a share cannot be captured. The share goes on without
/// it.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum StreamAudioError {
    /// This platform or version cannot capture that scope (process loopback
    /// needs Windows 10 2004 or later).
    #[error("stream audio is not supported here")]
    Unsupported,
    /// The capture failed to start.
    #[error("stream audio failed to start: {0}")]
    Failed(String),
}

/// A running capture of a share's sound, owned by the engine next to the
/// share's send pipeline. Dropping it stops it.
pub trait StreamAudioCapture: Send {
    /// What it captures.
    fn scope(&self) -> StreamAudioScope;

    /// Stops capturing. Idempotent.
    fn stop(&mut self);
}

/// Makes stream audio captures: implemented by the audio crate.
pub trait StreamAudioProvider: Send + Sync {
    /// Starts capturing `scope`.
    ///
    /// # Errors
    ///
    /// Why it cannot; the share goes on silent.
    fn start(
        &self,
        scope: StreamAudioScope,
    ) -> Result<Box<dyn StreamAudioCapture>, StreamAudioError>;
}
