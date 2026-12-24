//! Audio devices behind a trait: lists, the default device, capture and
//! playback streams, and what changes while the client runs.
//!
//! | Module | What it holds |
//! |---|---|
//! | this one | [`AudioBackend`], [`AudioStream`], the types they speak in, and [`DeviceWatcher`] |
//! | [`manager`] | Opening and switching streams with a way back when the new device fails |
//! | [`virtual_device`] | The null device and the loopback device, for tests and for running without hardware |
//! | [`cpal_backend`] | The real devices of a computer, through `cpal` |
//! | `aaudio_backend` | The real devices of an Android phone, through AAudio |
//! | `ios` | The real devices of an iPhone: the voice-processing unit and the audio session |
//! | [`call`] | The call of a phone: its devices, its mode, when it begins, ends and is interrupted |
//! | `callback` | What the callback of a device does with its samples |
//! | `permission` | Whether the system lets the program hear the microphone |
//!
//! # The contract of a stream
//!
//! A stream moves samples between a device and a ring
//! ([`crate::ring`]), and that is all its callback does: no allocation, no
//! lock, no system call (`docs/architecture/02-target-architecture.md`
//! section 6). Everything else happens on the audio worker, at the other
//! end of the ring.
//!
//! - A **capture** stream writes mono samples at the rate of its device
//!   into its ring; the worker converts them to 48 kHz. When the ring is
//!   full the newest samples are dropped and counted.
//! - A **playback** stream reads interleaved stereo frames at its own rate
//!   from its ring and maps them to the channels of its device. When the
//!   ring is empty it plays silence and counts it.
//!
//! A stream that breaks does not call anyone. It records what happened in
//! its [`StreamHealth`], which is a few atomics, and whoever owns the
//! stream reads that when it polls ([`manager::DeviceManager::poll`]).
//!
//! # Notifications
//!
//! No system tells everything about devices that come and go. So changes of the
//! list and of the default device are found by listing the devices at an interval
//! ([`DEVICE_POLL_INTERVAL_MS`]) and comparing ([`DeviceWatcher`]), on the
//! thread that owns the backend, never in a callback or the audio worker.

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};

use thiserror::Error;

use crate::ring::{SampleConsumer, SampleProducer};

#[cfg(target_os = "android")]
pub mod aaudio_backend;
pub mod call;
mod callback;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub mod cpal_backend;
#[cfg(any(target_os = "ios", test))]
pub mod ios;
pub mod manager;
#[cfg(not(target_os = "android"))]
mod permission;
pub mod virtual_device;

/// How long a ring between a device and the worker is, in milliseconds of
/// sound at the rate of the device. It bounds what piles up when the other
/// side stalls; in steady state a ring holds 10 to 20 ms.
pub const DEVICE_RING_MS: u32 = 100;

/// How often the owner of a backend lists its devices to find changes, in
/// milliseconds.
pub const DEVICE_POLL_INTERVAL_MS: u64 = 1_000;

/// Which way a device moves sound.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Direction {
    /// A microphone.
    Capture,
    /// Speakers or headphones.
    Playback,
}

/// The stable identifier of a device, as its backend gives it. It can be
/// saved and found again after a restart.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct DeviceId(pub String);

impl DeviceId {
    /// An identifier from text.
    #[must_use]
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }
}

/// A device as a list shows it (`DeviceInfo`).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct DeviceInfo {
    /// Its identifier.
    pub id: DeviceId,
    /// Its name for the user.
    pub name: String,
}

impl DeviceInfo {
    /// A device with this identifier and name.
    #[must_use]
    pub fn new(id: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            id: DeviceId::new(id),
            name: name.into(),
        }
    }
}

/// The devices of one direction at one moment.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DeviceList {
    /// The devices, in the order of the backend.
    pub devices: Vec<DeviceInfo>,
    /// The device the system uses by default, if there is one.
    pub default: Option<DeviceId>,
}

impl DeviceList {
    /// The position of a device in the list.
    #[must_use]
    pub fn position(&self, id: &DeviceId) -> Option<usize> {
        self.devices.iter().position(|device| &device.id == id)
    }

    /// Whether the list has a device.
    #[must_use]
    pub fn contains(&self, id: &DeviceId) -> bool {
        self.position(id).is_some()
    }
}

/// Which device a stream is opened on.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum DeviceChoice {
    /// Whatever the system uses by default, also when that changes.
    #[default]
    Default,
    /// This device.
    Specific(DeviceId),
}

/// Why a device could not be listed, opened, started or stopped.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum DeviceError {
    /// The system has no device of that direction.
    #[error("there is no {0:?} device")]
    NoDevice(Direction),
    /// The device asked for is not there.
    #[error("the device {} is not available", .0.0)]
    NotFound(DeviceId),
    /// The device offers no format this crate can use.
    #[error("the device offers no usable format: {0}")]
    UnsupportedFormat(String),
    /// The user, or whoever runs the machine, does not let the program
    /// hear the microphone.
    #[error("the system does not let the program use the microphone")]
    NotAllowed,
    /// The system asks the user right now whether the program may hear the
    /// microphone.
    #[error("the user was not yet asked for the microphone, or has not answered")]
    NotAnswered,
    /// Something more important has the sound of the phone for a while.
    #[error("the sound is interrupted by something more important")]
    Interrupted,
    /// The device or the system refused.
    #[error("the audio system refused: {0}")]
    Backend(String),
}

impl DeviceError {
    /// The device is there, and what is in the way can go at any moment:
    /// the user allows it, an interruption ends. It is worth trying again.
    #[must_use]
    pub const fn may_pass(&self) -> bool {
        matches!(
            self,
            Self::NotAllowed | Self::NotAnswered | Self::Interrupted
        )
    }
}

/// The state of a stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StreamStatus {
    /// The stream works, started or not.
    Ok,
    /// The device is gone: unplugged or disabled.
    Lost,
    /// The stream must be opened again: the default device changed, or
    /// the system changed the format of the device.
    Invalidated,
    /// The stream failed for another reason.
    Failed,
}

/// What a stream reports about itself: written by its callbacks, read by
/// anyone. Only atomics.
#[derive(Debug, Default)]
pub struct StreamHealth {
    status: AtomicU8,
    xruns: AtomicU64,
    callbacks: AtomicU64,
}

impl StreamHealth {
    /// The state of the stream.
    #[must_use]
    pub fn status(&self) -> StreamStatus {
        match self.status.load(Ordering::Relaxed) {
            0 => StreamStatus::Ok,
            1 => StreamStatus::Lost,
            2 => StreamStatus::Invalidated,
            _ => StreamStatus::Failed,
        }
    }

    /// How often the device reported that it ran dry or over.
    #[must_use]
    pub fn xruns(&self) -> u64 {
        self.xruns.load(Ordering::Relaxed)
    }

    /// How often the device asked for or delivered samples.
    #[must_use]
    pub fn callbacks(&self) -> u64 {
        self.callbacks.load(Ordering::Relaxed)
    }

    /// Records a state. Safe in a callback.
    pub fn set_status(&self, status: StreamStatus) {
        let value = match status {
            StreamStatus::Ok => 0,
            StreamStatus::Lost => 1,
            StreamStatus::Invalidated => 2,
            StreamStatus::Failed => 3,
        };
        self.status.store(value, Ordering::Relaxed);
    }

    /// What the start of a stream says when the device may go away between
    /// the opening and the start, as on a phone whose route moves late.
    /// `disconnected` is what the stream knows of itself. Such a stream is
    /// an open one that broke: it is recorded as
    /// [`StreamStatus::Invalidated`] and its owner opens it again. Any other
    /// failure stays one.
    pub fn started(
        &self,
        result: Result<(), DeviceError>,
        disconnected: bool,
    ) -> Result<(), DeviceError> {
        if result.is_err() && (disconnected || self.status() == StreamStatus::Invalidated) {
            self.set_status(StreamStatus::Invalidated);
            return Ok(());
        }
        result
    }

    /// Counts an underrun or overrun of the device. Safe in a callback.
    pub fn note_xrun(&self) {
        self.xruns.fetch_add(1, Ordering::Relaxed);
    }

    /// Counts a callback. Safe in a callback.
    pub fn note_callback(&self) {
        self.callbacks.fetch_add(1, Ordering::Relaxed);
    }
}

/// An open stream. Dropping it closes the device.
///
/// A stream stays on the thread that opened it: the handles of some
/// systems must.
pub trait AudioStream {
    /// The device the stream runs on.
    fn device(&self) -> &DeviceInfo;

    /// Starts the stream. A new stream is stopped. One whose device went
    /// away since it was opened may start and say so in its health.
    fn start(&mut self) -> Result<(), DeviceError>;

    /// Stops the stream; it can be started again.
    fn stop(&mut self) -> Result<(), DeviceError>;

    /// What the stream reports about itself.
    fn health(&self) -> &Arc<StreamHealth>;
}

/// An open capture stream and the end of its ring that the audio worker
/// reads.
pub struct CaptureStream {
    /// The stream.
    pub stream: Box<dyn AudioStream>,
    /// Mono samples at [`CaptureStream::sample_rate`].
    pub samples: SampleConsumer,
    /// The rate of the samples in the ring.
    pub sample_rate: u32,
}

/// An open playback stream and the end of its ring that the audio worker
/// writes.
pub struct PlaybackStream {
    /// The stream.
    pub stream: Box<dyn AudioStream>,
    /// Interleaved stereo frames at [`PlaybackStream::sample_rate`].
    pub samples: SampleProducer,
    /// The rate of the frames in the ring.
    pub sample_rate: u32,
    /// How many frames the device takes per callback in steady state, its
    /// period, when the backend says so. A virtual device has none.
    pub period_frames: Option<u32>,
}

impl PlaybackStream {
    /// Queues silence for the first callbacks of the stream
    /// ([`start_lead_frames`]), so that they do not run dry while the
    /// writer of the ring is still being handed it. Call it before the
    /// stream starts. Returns the frames queued: none when the period is
    /// unknown.
    pub fn prime(&mut self) -> usize {
        let frames = start_lead_frames(self.period_frames);
        self.samples
            .write_from_iter(frames * 2, core::iter::repeat_n(0.0, frames * 2))
            / 2
    }
}

/// How many device periods of sound a playback stream needs when it
/// starts. WASAPI in shared mode asks for its whole buffer in the first
/// callback, a little more than two periods (1056 frames for a period of
/// 480 on the devices measured), and for one period at a time after that.
pub const START_LEAD_PERIODS: u32 = 3;

/// The frames a playback stream with this period needs queued when it
/// starts: [`START_LEAD_PERIODS`] periods, none when the period is unknown.
#[must_use]
pub fn start_lead_frames(period_frames: Option<u32>) -> usize {
    period_frames.map_or(0, |period| period as usize * START_LEAD_PERIODS as usize)
}

/// The audio system.
pub trait AudioBackend {
    /// The devices of a direction and the default one, now.
    fn devices(&self, direction: Direction) -> Result<DeviceList, DeviceError>;

    /// Opens a capture stream. It is not started.
    fn open_capture(&mut self, choice: &DeviceChoice) -> Result<CaptureStream, DeviceError>;

    /// Opens a playback stream. It is not started.
    fn open_playback(&mut self, choice: &DeviceChoice) -> Result<PlaybackStream, DeviceError>;
}

/// The size in samples of the ring of a stream: [`DEVICE_RING_MS`] at
/// `sample_rate`, for `channels` channels.
#[must_use]
pub fn ring_capacity(sample_rate: u32, channels: usize) -> usize {
    (sample_rate as usize * DEVICE_RING_MS as usize / 1_000) * channels
}

/// A change of the devices of the system.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeviceEvent {
    /// A device appeared.
    Added {
        /// Its direction.
        direction: Direction,
        /// The device.
        device: DeviceInfo,
    },
    /// A device disappeared.
    Removed {
        /// Its direction.
        direction: Direction,
        /// The device.
        device: DeviceInfo,
    },
    /// The system uses another device by default, or none.
    DefaultChanged {
        /// The direction.
        direction: Direction,
        /// The new default device.
        default: Option<DeviceId>,
    },
}

/// Finds what changed between two listings of the devices. Pure: it is
/// given the lists.
#[derive(Clone, Debug, Default)]
pub struct DeviceWatcher {
    capture: Option<DeviceList>,
    playback: Option<DeviceList>,
}

impl DeviceWatcher {
    /// A watcher that has seen nothing yet.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Takes the current list of a direction and appends what changed
    /// since the last one to `events`. The first list of a direction is the
    /// base: it gives no events.
    pub fn update(
        &mut self,
        direction: Direction,
        list: &DeviceList,
        events: &mut Vec<DeviceEvent>,
    ) {
        let known = match direction {
            Direction::Capture => &mut self.capture,
            Direction::Playback => &mut self.playback,
        };
        if let Some(previous) = known {
            if previous == list {
                return;
            }
            for device in &previous.devices {
                if !list.contains(&device.id) {
                    events.push(DeviceEvent::Removed {
                        direction,
                        device: device.clone(),
                    });
                }
            }
            for device in &list.devices {
                if !previous.contains(&device.id) {
                    events.push(DeviceEvent::Added {
                        direction,
                        device: device.clone(),
                    });
                }
            }
            if previous.default != list.default {
                events.push(DeviceEvent::DefaultChanged {
                    direction,
                    default: list.default.clone(),
                });
            }
        }
        *known = Some(list.clone());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_playback_stream_is_primed_for_its_first_callbacks() {
        let mut backend = virtual_device::VirtualBackend::null();
        let mut stream = backend
            .open_playback(&DeviceChoice::Default)
            .expect("the virtual speakers open");
        // A virtual device has no period: nothing is queued.
        assert_eq!(stream.prime(), 0);
        assert_eq!(stream.samples.queued(), 0);
        // WASAPI's usual period: three of them, in silence.
        stream.period_frames = Some(480);
        assert_eq!(stream.prime(), 1_440);
        assert_eq!(stream.samples.queued(), 2_880);
        assert_eq!(start_lead_frames(Some(1_024)), 3_072);
    }

    #[test]
    fn a_stream_that_broke_before_its_start_is_open_and_broken() {
        let refused = || Err(DeviceError::Backend("the state is wrong".to_owned()));
        // The stream knows it, or the error callback was faster.
        for (known, status) in [(true, StreamStatus::Ok), (false, StreamStatus::Invalidated)] {
            let health = StreamHealth::default();
            health.set_status(status);
            assert_eq!(health.started(refused(), known), Ok(()));
            assert_eq!(health.status(), StreamStatus::Invalidated);
        }
        // Any other refusal is one, and nothing opens the stream again.
        let health = StreamHealth::default();
        assert_eq!(health.started(refused(), false), refused());
        assert_eq!(health.status(), StreamStatus::Ok);
    }

    fn list(devices: &[&str], default: Option<&str>) -> DeviceList {
        DeviceList {
            devices: devices
                .iter()
                .map(|id| DeviceInfo::new(*id, id.to_uppercase()))
                .collect(),
            default: default.map(DeviceId::new),
        }
    }

    #[test]
    fn the_first_list_is_the_base() {
        let mut watcher = DeviceWatcher::new();
        let mut events = Vec::new();
        watcher.update(
            Direction::Capture,
            &list(&["a", "b"], Some("a")),
            &mut events,
        );
        assert!(events.is_empty());
        watcher.update(
            Direction::Capture,
            &list(&["a", "b"], Some("a")),
            &mut events,
        );
        assert!(events.is_empty());
    }

    #[test]
    fn devices_that_come_and_go_are_reported() {
        let mut watcher = DeviceWatcher::new();
        let mut events = Vec::new();
        watcher.update(
            Direction::Playback,
            &list(&["a", "b"], Some("a")),
            &mut events,
        );
        watcher.update(
            Direction::Playback,
            &list(&["b", "c"], Some("b")),
            &mut events,
        );
        assert_eq!(
            events,
            [
                DeviceEvent::Removed {
                    direction: Direction::Playback,
                    device: DeviceInfo::new("a", "A"),
                },
                DeviceEvent::Added {
                    direction: Direction::Playback,
                    device: DeviceInfo::new("c", "C"),
                },
                DeviceEvent::DefaultChanged {
                    direction: Direction::Playback,
                    default: Some(DeviceId::new("b")),
                },
            ]
        );
    }

    #[test]
    fn the_directions_are_watched_apart() {
        let mut watcher = DeviceWatcher::new();
        let mut events = Vec::new();
        watcher.update(
            Direction::Capture,
            &list(&["mic"], Some("mic")),
            &mut events,
        );
        watcher.update(
            Direction::Playback,
            &list(&["out"], Some("out")),
            &mut events,
        );
        watcher.update(Direction::Capture, &list(&[], None), &mut events);
        assert_eq!(
            events,
            [
                DeviceEvent::Removed {
                    direction: Direction::Capture,
                    device: DeviceInfo::new("mic", "MIC"),
                },
                DeviceEvent::DefaultChanged {
                    direction: Direction::Capture,
                    default: None,
                },
            ]
        );
    }

    #[test]
    fn a_stream_reports_through_atomics() {
        let health = StreamHealth::default();
        assert_eq!(health.status(), StreamStatus::Ok);
        health.note_callback();
        health.note_xrun();
        health.note_xrun();
        assert_eq!((health.callbacks(), health.xruns()), (1, 2));
        for status in [
            StreamStatus::Lost,
            StreamStatus::Invalidated,
            StreamStatus::Failed,
            StreamStatus::Ok,
        ] {
            health.set_status(status);
            assert_eq!(health.status(), status);
        }
    }

    #[test]
    fn a_ring_holds_a_tenth_of_a_second() {
        assert_eq!(ring_capacity(48_000, 1), 4_800);
        assert_eq!(ring_capacity(48_000, 2), 9_600);
        assert_eq!(ring_capacity(44_100, 2), 8_820);
    }
}
