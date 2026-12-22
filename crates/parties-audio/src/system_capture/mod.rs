//! The sound of the system, for the sound of a shared screen or window.
//!
//! A screen share carries the sound of what is shared: the whole mix of the
//! system except what this process plays (so that the voices the client
//! plays are not sent back), or, for a window share, what the process tree
//! behind the window plays. This module captures it; encoding and sending
//! are not here.
//!
//! It takes the place of `client/src/windows/stream_audio_capture.cpp` of
//! the C++ client, without its Opus encoder and its 20 ms frames: the sink
//! gets the samples as the device delivers them.
//!
//! ```no_run
//! use parties_audio::system_capture::{self, CaptureEvent, CaptureScope};
//!
//! let capture = system_capture::start_with_events(
//!     CaptureScope::System,
//!     |stereo_48k: &[f32]| {
//!         // On the capture thread: hand the block to the encoder's queue.
//!         let _frames = stereo_48k.len() / system_capture::CHANNELS;
//!     },
//!     |event| match event {
//!         CaptureEvent::Silence => { /* nothing to hear: stop sending */ }
//!         CaptureEvent::Discontinuity => { /* drop a half-filled frame */ }
//!         CaptureEvent::Ended(_reason) => { /* the share goes on silent */ }
//!         _ => {}
//!     },
//! )?;
//! // ... the share runs ...
//! drop(capture); // stops the capture and joins its thread
//! # Ok::<(), system_capture::SystemCaptureError>(())
//! ```
//!
//! # The contract
//!
//! - **The sink** gets interleaved stereo `f32` at 48 kHz
//!   ([`SAMPLE_RATE`], [`CHANNELS`]), every sample finite and within ±1, in
//!   blocks of whatever size the device gives (10 ms on the systems seen),
//!   never empty and never more than [`MAX_BLOCK_FRAMES`] frames. It runs
//!   on the capture thread, while the packet of the device is held: it
//!   should hand the samples on and return. A sink that is slow makes the
//!   device drop sound.
//! - **No lock is held** while a callback runs. The thread and the handle
//!   share atomics only, so a callback may call anything of the owner and
//!   anything of the handle.
//! - **Dropping the handle** ([`SystemCapture`]) stops the capture and
//!   joins its thread: when the drop returns, neither callback runs or will
//!   run. [`SystemCapture::stop`] does the same and leaves the handle to be
//!   asked for its state and counts. Stopping or dropping the handle inside
//!   a callback cannot join the thread it runs on: the capture is stopped,
//!   the callbacks get nothing after the packet at hand, and the thread
//!   finishes by itself after the callback returns.
//! - **A callback that panics** ends the capture: the thread unwinds,
//!   leaves the device, and the state becomes
//!   [`CaptureState::Ended`] with `E_UNEXPECTED`. No event is sent for it.
//! - **Silence is not delivered.** While nothing plays in the scope the
//!   sink is not called at all, so a sender that sends what the sink gets
//!   stops by itself. After sound, one second of quiet is still delivered
//!   ([`silence::SILENCE_HOLD_FRAMES`]), then [`CaptureEvent::Silence`] is
//!   sent and the calls stop until there is something to hear again. What
//!   the sink saw last is therefore quiet, and the next block does not
//!   continue it in time. [`SystemCapture::is_silent`] tells the same to
//!   who polls. See [`silence`] for the rule.
//! - **The capture can end by itself**: the process whose tree is captured
//!   exits, or the audio service takes the stream away (it restarted, the
//!   session changed). The thread then leaves the device and the owner
//!   learns it both ways: [`CaptureEvent::Ended`] on the event callback,
//!   once, and [`SystemCapture::state`] for who polls. Nothing restarts by
//!   itself: the owner drops the handle and, if it wants, starts again.
//!   [`state`] has the states.
//! - **Errors are typed** ([`SystemCaptureError`]): "this system cannot do
//!   it" ([`activation::Unsupported`]) is told from "it failed", which
//!   carries the step and the `HRESULT`.
//!
//! # What the device does (Windows)
//!
//! Process loopback is a virtual device
//! (`VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK`) activated with
//! `ActivateAudioInterfaceAsync` and
//! `AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK`; [`activation`] has the
//! parameters per scope and the builds of Windows. What the C++ client
//! learned is kept:
//!
//! - The activation completes on a thread of the system, through a
//!   completion handler that must be agile; the capture waits for it at
//!   most [`ACTIVATION_TIMEOUT_MS`].
//! - The device delivers the format named at `IAudioClient::Initialize`,
//!   so 48 kHz stereo float is named, with
//!   `AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM` for whatever the mix of the
//!   system runs at, in shared mode, with the loopback and the event flag
//!   and a buffer of 20 ms. [`mod@format`] has what happens if a system
//!   refuses that format.
//! - Reads are driven by the event of the device. The thread also wakes
//!   every [`WAIT_TIMEOUT_MS`] without one and asks the device for a
//!   packet, which is how it learns of a stream the service took away.
//! - A packet flagged `AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY` does not
//!   continue the one before: [`CaptureEvent::Discontinuity`] says so
//!   before its blocks, so that a sender does not splice the two into one
//!   encoder frame.
//! - Samples that are not finite appear while audio graphs change: they
//!   are zeroed ([`mod@format`]).
//! - **When the target process exits**, nothing in the C++ client noticed:
//!   its read loop had no case for it and went on waiting, so the device
//!   is taken not to report it (a stream of a process that plays nothing
//!   stays open and quiet, see below). The capture therefore watches the
//!   process itself and ends with [`EndReason::TargetExited`]. A process
//!   that cannot be opened for watching (access denied: a protected
//!   process) is captured without the watch; the capture then runs, silent
//!   at the latest when the process is gone, until the owner drops it.
//!   Processes the target started may outlive it; the capture ends with
//!   the target all the same, as the window that was shared is gone with
//!   it.
//!
//! What was run on a real system (Windows 11 build 26200, 2026-11-16): both
//! scopes for one second each, with 48 kHz stereo float taken at the first
//! attempt and 99 packets of 480 frames in the second. The device goes on
//! delivering packets while nothing plays, without flagging them:
//! [`silence`] has the numbers and what follows from them. Not run: a
//! capture compared with a tone that is played, the exit of a target, a
//! restart of the audio service, any Windows 10.
//!
//! # What the system does (macOS)
//!
//! ScreenCaptureKit gives the sound of the system without that of this
//! process, or the sound of one application, in the wanted format. The
//! contract above is the same, and so is all that decides something. A
//! program without a window is no application to the system:
//! [`SystemCaptureError::NoSuchProcess`]. It
//! takes the permission to record the screen; without it [`start`] answers
//! [`activation::Unsupported::NotAllowed`] and asks nobody.
//!
//! # `unsafe`
//!
//! The calls of the system are in the Windows and the macOS part of this
//! module. Everything else here is safe code that runs and is tested on
//! every platform: [`activation`], [`mod@format`], [`silence`], [`state`],
//! [`pipeline`].
//!
//! On any other system, [`start`] answers
//! [`activation::Unsupported::Platform`].

use std::sync::Arc;

use thiserror::Error;

pub mod activation;
pub mod format;
pub mod pipeline;
pub mod silence;
pub mod state;

#[cfg(windows)]
#[path = "windows.rs"]
mod platform;

#[cfg(target_os = "macos")]
#[path = "macos.rs"]
mod platform;

#[cfg(not(any(windows, target_os = "macos")))]
#[path = "unsupported.rs"]
mod platform;

pub use activation::Unsupported;
pub use format::SourceFormat;
pub use pipeline::CaptureStats;
pub use state::{CaptureState, EndReason};

use pipeline::Counters;
use state::{Lifecycle, Transition};

/// The rate of what the sink gets, in frames per second.
pub const SAMPLE_RATE: u32 = 48_000;

/// The channels of what the sink gets, interleaved: left, right.
pub const CHANNELS: usize = 2;

/// The most frames one call of the sink carries: 20 ms. A larger packet of
/// the device is delivered in several calls.
pub const MAX_BLOCK_FRAMES: usize = 960;

/// How long the start waits for the activation of the device to complete,
/// as the C++ client did.
pub const ACTIVATION_TIMEOUT_MS: u64 = 5_000;

/// How long the capture thread waits for the device before it looks at it
/// anyway.
pub const WAIT_TIMEOUT_MS: u32 = 100;

/// The most packets the capture thread takes from the device before it
/// looks at the stop event again.
pub const MAX_PACKETS_PER_WAKE: usize = 64;

/// What to capture.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CaptureScope {
    /// Everything the system plays, except what this process and the
    /// processes it started play: the sound of a screen share.
    System,
    /// What one process and the processes it started play: the sound of a
    /// window share.
    ProcessTree {
        /// The id of the process that owns the shared window.
        process_id: u32,
    },
}

/// What a capture tells its owner besides samples. Sent on the capture
/// thread, in order with the calls of the sink.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum CaptureEvent {
    /// There is nothing to hear any more: the sink will not be called until
    /// there is. What it got last was quiet; what it gets next does not
    /// continue it in time.
    Silence,
    /// The device dropped sound, or began a new timeline: the next block
    /// does not continue the last one. Only sent while there is something
    /// to hear.
    Discontinuity,
    /// The capture ended by itself and its thread has left the device. Sent
    /// once, last, and never after the owner stopped the capture.
    Ended(EndReason),
}

/// The step of a start that failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Stage {
    /// Making the stop event (`CreateEventW`).
    StopEvent,
    /// Joining the multithreaded apartment (`CoInitializeEx`).
    Apartment,
    /// Activating the device (`ActivateAudioInterfaceAsync` and its
    /// result). A timeout is reported as `HRESULT_FROM_WIN32(WAIT_TIMEOUT)`.
    Activate,
    /// Naming the format (`IAudioClient::Initialize`).
    Initialize,
    /// Making or setting the event of the device
    /// (`IAudioClient::SetEventHandle`).
    DeviceEvent,
    /// Getting the capture client (`IAudioClient::GetService`).
    CaptureClient,
    /// Starting the stream (`IAudioClient::Start`).
    Start,
}

impl core::fmt::Display for Stage {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter.write_str(match self {
            Self::StopEvent => "making the stop event",
            Self::Apartment => "joining the COM apartment",
            Self::Activate => "activating process loopback",
            Self::Initialize => "naming the format",
            Self::DeviceEvent => "setting the event of the device",
            Self::CaptureClient => "getting the capture client",
            Self::Start => "starting the stream",
        })
    }
}

/// Why a capture did not start. The share goes on without its sound.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Error)]
#[non_exhaustive]
pub enum SystemCaptureError {
    /// This system cannot capture the sound of the system: nothing is built
    /// for it, its Windows is too old, or the user of a Mac does not let
    /// the program record the screen. Trying again will not help.
    #[error("the sound of the system cannot be captured here: {0}")]
    Unsupported(#[from] Unsupported),
    /// The process whose tree was to be captured does not exist, or has
    /// exited already.
    #[error("process {process_id} does not exist")]
    NoSuchProcess {
        /// The process id that was asked for.
        process_id: u32,
    },
    /// The system can do it, and it failed.
    #[error(
        "capturing the sound of the system failed while {stage}: code {hresult} ({hresult:#010x})"
    )]
    Failed {
        /// The step that failed.
        stage: Stage,
        /// What it answered: an `HRESULT`, or the code of an error of macOS.
        hresult: i32,
    },
    /// The capture thread could not be started, or died while it started.
    #[error("the capture thread could not be started")]
    Thread,
}

/// What the handle and the capture thread share: atomics, no lock.
#[derive(Debug)]
struct Shared {
    lifecycle: Lifecycle,
    counters: Arc<Counters>,
}

/// Marks the capture as ended if its thread unwinds: a callback of the
/// owner panicked.
#[cfg(any(windows, target_os = "macos"))]
struct EndOnPanic<'a>(&'a Shared);

#[cfg(any(windows, target_os = "macos"))]
impl Drop for EndOnPanic<'_> {
    fn drop(&mut self) {
        /// `E_UNEXPECTED`.
        const UNEXPECTED: i32 = 0x8000_FFFF_u32 as i32;
        if std::thread::panicking() {
            self.0.lifecycle.apply(Transition::Ended(EndReason::Failed {
                hresult: UNEXPECTED,
            }));
        }
    }
}

/// The sink of a capture, as the capture thread owns it.
type Sink = Box<dyn FnMut(&[f32]) + Send>;

/// The event callback of a capture, as the capture thread owns it.
type Events = Box<dyn FnMut(CaptureEvent) + Send>;

/// Whether this system can capture `scope`, as far as can be told without
/// trying: the platform and the build of Windows.
///
/// # Errors
///
/// Why it cannot.
pub fn support(scope: CaptureScope) -> Result<(), Unsupported> {
    platform::support(scope)
}

/// Starts capturing `scope`. `sink` gets the samples on the capture thread;
/// see the [module documentation](self) for the contract.
///
/// That the capture ended by itself is to be read from
/// [`SystemCapture::state`], and that it is silent from
/// [`SystemCapture::is_silent`]; [`start_with_events`] tells both.
///
/// # Errors
///
/// [`SystemCaptureError`]: the system cannot do it, the process does not
/// exist, or a step failed.
pub fn start<S>(scope: CaptureScope, sink: S) -> Result<SystemCapture, SystemCaptureError>
where
    S: FnMut(&[f32]) + Send + 'static,
{
    start_with_events(scope, sink, |_| {})
}

/// Starts capturing `scope`, like [`start`], and sends what else happens to
/// `on_event`, on the capture thread and in order with the calls of `sink`.
///
/// The call returns when the device runs, or with the reason why it does
/// not: it waits for the activation, at most [`ACTIVATION_TIMEOUT_MS`].
///
/// # Errors
///
/// [`SystemCaptureError`]: the system cannot do it, the process does not
/// exist, or a step failed.
pub fn start_with_events<S, E>(
    scope: CaptureScope,
    sink: S,
    on_event: E,
) -> Result<SystemCapture, SystemCaptureError>
where
    S: FnMut(&[f32]) + Send + 'static,
    E: FnMut(CaptureEvent) + Send + 'static,
{
    let shared = Arc::new(Shared {
        lifecycle: Lifecycle::new(),
        counters: Arc::new(Counters::new()),
    });
    let (running, source_format) = platform::start(
        scope,
        Box::new(sink),
        Box::new(on_event),
        Arc::clone(&shared),
    )?;
    Ok(SystemCapture {
        scope,
        source_format,
        shared,
        running,
    })
}

/// A running capture. Dropping it stops the capture and joins its thread.
#[derive(Debug)]
pub struct SystemCapture {
    scope: CaptureScope,
    source_format: SourceFormat,
    shared: Arc<Shared>,
    running: platform::Running,
}

impl SystemCapture {
    /// What it captures.
    #[must_use]
    pub const fn scope(&self) -> CaptureScope {
        self.scope
    }

    /// The format the device delivers, before the conversion to what the
    /// sink gets. [`SourceFormat::WANTED`] unless the system refused it.
    #[must_use]
    pub const fn source_format(&self) -> SourceFormat {
        self.source_format
    }

    /// Where the capture is in its life: running, ended by itself (and
    /// why), or stopped.
    #[must_use]
    pub fn state(&self) -> CaptureState {
        self.shared.lifecycle.state()
    }

    /// Whether there is nothing to hear now, so that the sink is not being
    /// called. True from the start until the first sound.
    #[must_use]
    pub fn is_silent(&self) -> bool {
        self.shared.counters.is_silent()
    }

    /// What the capture has done so far.
    #[must_use]
    pub fn stats(&self) -> CaptureStats {
        self.shared.counters.snapshot()
    }

    /// Stops the capture and joins its thread: when this returns, neither
    /// callback runs or will run. Does nothing the second time.
    ///
    /// Called inside a callback, it cannot join the thread it runs on: the
    /// capture is stopped and the thread finishes after the callback
    /// returns.
    pub fn stop(&mut self) {
        self.shared.lifecycle.apply(Transition::Stopped);
        self.running.stop();
    }
}

impl Drop for SystemCapture {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_handle_can_move_to_another_thread() {
        fn assert_send<T: Send>() {}
        assert_send::<SystemCapture>();
    }

    #[test]
    fn the_errors_say_what_failed_and_with_which_answer() {
        let failed = SystemCaptureError::Failed {
            stage: Stage::Initialize,
            hresult: 0x8889_0008_u32 as i32,
        };
        assert_eq!(
            failed.to_string(),
            "capturing the sound of the system failed while naming the format: code -2004287480 (0x88890008)"
        );
        let unsupported = SystemCaptureError::from(Unsupported::Platform);
        assert_eq!(
            unsupported.to_string(),
            "the sound of the system cannot be captured here: nothing is built for this system"
        );
        assert_eq!(
            SystemCaptureError::NoSuchProcess { process_id: 7 }.to_string(),
            "process 7 does not exist"
        );
    }

    #[test]
    fn process_zero_is_refused_before_anything_is_opened() {
        let result = start(CaptureScope::ProcessTree { process_id: 0 }, |_| {});
        match result {
            // Where nothing is built the platform is the first answer.
            Err(
                SystemCaptureError::NoSuchProcess { process_id: 0 }
                | SystemCaptureError::Unsupported(Unsupported::Platform),
            ) => {}
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[cfg(not(any(windows, target_os = "macos")))]
    #[test]
    fn no_other_system_is_supported() {
        assert_eq!(support(CaptureScope::System), Err(Unsupported::Platform));
        assert_eq!(
            start(CaptureScope::System, |_| {}).map(|_| ()),
            Err(SystemCaptureError::Unsupported(Unsupported::Platform))
        );
    }
}
