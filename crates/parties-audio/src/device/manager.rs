//! Opening and switching the streams of the client, with a way back.
//!
//! A port of the device handling of `AudioEngine`
//! (`client/src/audio_engine.cpp`: `init_devices`, `start`, `stop`,
//! `reconfigure_devices`), over any [`AudioBackend`]:
//!
//! - A device that is not in the list is refused before anything is
//!   touched.
//! - Asking for the device already in use changes nothing.
//! - Otherwise the stream is closed and the new device opened, and started
//!   if the manager is running. If that fails, the device from before is
//!   opened again; if that fails too, the direction is left without a
//!   stream and both errors are reported.
//!
//! What differs from the C++: a switch reopens only the direction that
//! changes (the C++ closed and reopened both devices); a device is named
//! by its identifier; and [`DeviceManager::poll`] reports devices that
//! came, went or broke, which the C++ never looked for.
//!
//! The manager lives on the thread that owns the backend. Each stream it
//! opens comes with one end of a ring ([`CaptureEnd`], [`PlaybackEnd`]);
//! the caller hands that to the audio worker.

use super::{
    AudioBackend, AudioStream, DeviceChoice, DeviceError, DeviceEvent, DeviceInfo, DeviceWatcher,
    Direction, StreamStatus,
};
use crate::ring::{SampleConsumer, SampleProducer};

/// The worker's end of a capture stream: mono samples at `sample_rate`.
#[derive(Debug)]
pub struct CaptureEnd {
    /// The ring to read.
    pub samples: SampleConsumer,
    /// The rate of the samples.
    pub sample_rate: u32,
}

/// The worker's end of a playback stream: interleaved stereo frames at
/// `sample_rate`.
#[derive(Debug)]
pub struct PlaybackEnd {
    /// The ring to write.
    pub samples: SampleProducer,
    /// The rate of the frames.
    pub sample_rate: u32,
    /// The period of the device in frames, when it is known: the worker
    /// keeps more ahead of a device that takes more at a time.
    pub period_frames: Option<u32>,
}

/// How a switch of device ended. `E` is [`CaptureEnd`] or
/// [`PlaybackEnd`]: where one is given, the stream is new and its end
/// replaces the one the worker has.
#[derive(Debug)]
pub enum Switch<E> {
    /// The device asked for is the one in use. Nothing changed.
    Unchanged,
    /// The new device is open.
    Switched(E),
    /// The device asked for is not in the list. Nothing changed.
    Rejected(DeviceError),
    /// The new device failed and the device from before is open again.
    Restored {
        /// Why the new device failed.
        error: DeviceError,
        /// The end of the reopened stream.
        end: E,
    },
    /// The new device failed and the device from before could not be
    /// opened again: the direction has no stream.
    Failed {
        /// Why the new device failed.
        error: DeviceError,
        /// Why the device from before failed.
        restore_error: DeviceError,
    },
}

impl<E> Switch<E> {
    /// Whether the device asked for is in use now
    /// (`reconfigure_devices` returning `true`).
    #[must_use]
    pub const fn applied(&self) -> bool {
        matches!(self, Self::Unchanged | Self::Switched(_))
    }
}

/// Something the owner of the streams must know about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeviceNotice {
    /// The devices of the system changed.
    Devices(DeviceEvent),
    /// An open stream stopped working. The caller opens the direction
    /// again, on the same choice or on the default.
    StreamBroken {
        /// The direction of the stream.
        direction: Direction,
        /// The device it ran on.
        device: DeviceInfo,
        /// What happened to it.
        status: StreamStatus,
    },
    /// The devices could not be listed.
    ListFailed {
        /// The direction.
        direction: Direction,
        /// Why.
        error: DeviceError,
    },
}

struct Open {
    stream: Box<dyn AudioStream>,
    /// Whether the break of this stream has been reported.
    reported: bool,
}

/// The streams of the client. See the module documentation.
pub struct DeviceManager<B: AudioBackend> {
    backend: B,
    capture_choice: DeviceChoice,
    playback_choice: DeviceChoice,
    capture: Option<Open>,
    playback: Option<Open>,
    running: bool,
    watcher: DeviceWatcher,
}

impl<B: AudioBackend> core::fmt::Debug for DeviceManager<B> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("DeviceManager")
            .field("capture_choice", &self.capture_choice)
            .field("playback_choice", &self.playback_choice)
            .field("capture_open", &self.capture.is_some())
            .field("playback_open", &self.playback.is_some())
            .field("running", &self.running)
            .finish_non_exhaustive()
    }
}

impl<B: AudioBackend> DeviceManager<B> {
    /// A manager with no stream open, both directions on the system
    /// default.
    #[must_use]
    pub fn new(backend: B) -> Self {
        Self {
            backend,
            capture_choice: DeviceChoice::Default,
            playback_choice: DeviceChoice::Default,
            capture: None,
            playback: None,
            running: false,
            watcher: DeviceWatcher::new(),
        }
    }

    /// The backend.
    #[must_use]
    pub const fn backend(&self) -> &B {
        &self.backend
    }

    /// The device chosen for a direction.
    #[must_use]
    pub const fn choice(&self, direction: Direction) -> &DeviceChoice {
        match direction {
            Direction::Capture => &self.capture_choice,
            Direction::Playback => &self.playback_choice,
        }
    }

    /// The device a direction runs on, when it has a stream.
    #[must_use]
    pub fn device(&self, direction: Direction) -> Option<&DeviceInfo> {
        let open = match direction {
            Direction::Capture => self.capture.as_ref(),
            Direction::Playback => self.playback.as_ref(),
        };
        open.map(|open| open.stream.device())
    }

    /// Whether the streams are started.
    #[must_use]
    pub const fn running(&self) -> bool {
        self.running
    }

    /// Starts the streams that are open, playback first (`start`). A
    /// stream opened later is started as it is opened.
    pub fn start(&mut self) -> Result<(), DeviceError> {
        if let Some(open) = &mut self.playback {
            open.stream.start()?;
        }
        if let Some(open) = &mut self.capture
            && let Err(error) = open.stream.start()
        {
            if let Some(playback) = &mut self.playback {
                // Leave nothing half started.
                let _ = playback.stream.stop();
            }
            return Err(error);
        }
        self.running = true;
        Ok(())
    }

    /// Stops the streams (`stop`). They stay open.
    pub fn stop(&mut self) {
        for open in [&mut self.capture, &mut self.playback]
            .into_iter()
            .flatten()
        {
            // A stream that cannot be stopped is broken; `poll` says so.
            let _ = open.stream.stop();
        }
        self.running = false;
    }

    /// Closes the stream of a direction.
    pub fn close(&mut self, direction: Direction) {
        match direction {
            Direction::Capture => self.capture = None,
            Direction::Playback => self.playback = None,
        }
    }

    fn validate(&self, direction: Direction, choice: &DeviceChoice) -> Result<(), DeviceError> {
        if let DeviceChoice::Specific(id) = choice
            && !self.backend.devices(direction)?.contains(id)
        {
            return Err(DeviceError::NotFound(id.clone()));
        }
        Ok(())
    }

    fn open_capture_stream(&mut self, choice: &DeviceChoice) -> Result<CaptureEnd, DeviceError> {
        let mut opened = self.backend.open_capture(choice)?;
        if self.running {
            opened.stream.start()?;
        }
        self.capture = Some(Open {
            stream: opened.stream,
            reported: false,
        });
        Ok(CaptureEnd {
            samples: opened.samples,
            sample_rate: opened.sample_rate,
        })
    }

    fn open_playback_stream(&mut self, choice: &DeviceChoice) -> Result<PlaybackEnd, DeviceError> {
        let mut opened = self.backend.open_playback(choice)?;
        // The stream may call back before the worker has its ring: it
        // finds silence there, not nothing.
        opened.prime();
        if self.running {
            opened.stream.start()?;
        }
        self.playback = Some(Open {
            stream: opened.stream,
            reported: false,
        });
        Ok(PlaybackEnd {
            samples: opened.samples,
            sample_rate: opened.sample_rate,
            period_frames: opened.period_frames,
        })
    }

    /// Opens the capture stream on `choice`, or moves it there
    /// (`set_capture_device`). To open a broken stream again on the same
    /// device, close it first.
    pub fn switch_capture(&mut self, choice: DeviceChoice) -> Switch<CaptureEnd> {
        if let Err(error) = self.validate(Direction::Capture, &choice) {
            return Switch::Rejected(error);
        }
        if self.capture.is_some() && choice == self.capture_choice {
            return Switch::Unchanged;
        }
        let had_stream = self.capture.take().is_some();
        match self.open_capture_stream(&choice) {
            Ok(end) => {
                self.capture_choice = choice;
                Switch::Switched(end)
            }
            Err(error) => {
                self.capture = None;
                if !had_stream {
                    return Switch::Rejected(error);
                }
                let previous = self.capture_choice.clone();
                match self.open_capture_stream(&previous) {
                    Ok(end) => Switch::Restored { error, end },
                    Err(restore_error) => {
                        self.capture = None;
                        Switch::Failed {
                            error,
                            restore_error,
                        }
                    }
                }
            }
        }
    }

    /// Opens the playback stream on `choice`, or moves it there
    /// (`set_playback_device`).
    pub fn switch_playback(&mut self, choice: DeviceChoice) -> Switch<PlaybackEnd> {
        if let Err(error) = self.validate(Direction::Playback, &choice) {
            return Switch::Rejected(error);
        }
        if self.playback.is_some() && choice == self.playback_choice {
            return Switch::Unchanged;
        }
        let had_stream = self.playback.take().is_some();
        match self.open_playback_stream(&choice) {
            Ok(end) => {
                self.playback_choice = choice;
                Switch::Switched(end)
            }
            Err(error) => {
                self.playback = None;
                if !had_stream {
                    return Switch::Rejected(error);
                }
                let previous = self.playback_choice.clone();
                match self.open_playback_stream(&previous) {
                    Ok(end) => Switch::Restored { error, end },
                    Err(restore_error) => {
                        self.playback = None;
                        Switch::Failed {
                            error,
                            restore_error,
                        }
                    }
                }
            }
        }
    }

    /// Looks for what changed: lists the devices and reads the state of
    /// the open streams. Call it every
    /// [`DEVICE_POLL_INTERVAL_MS`](super::DEVICE_POLL_INTERVAL_MS), from
    /// the thread that owns the manager. What it finds is appended to
    /// `notices`; a broken stream is reported once.
    pub fn poll(&mut self, notices: &mut Vec<DeviceNotice>) {
        let mut events = Vec::new();
        for direction in [Direction::Capture, Direction::Playback] {
            match self.backend.devices(direction) {
                Ok(list) => self.watcher.update(direction, &list, &mut events),
                Err(error) => notices.push(DeviceNotice::ListFailed { direction, error }),
            }
        }
        notices.extend(events.into_iter().map(DeviceNotice::Devices));

        for (direction, open) in [
            (Direction::Capture, &mut self.capture),
            (Direction::Playback, &mut self.playback),
        ] {
            let Some(open) = open else { continue };
            let status = open.stream.health().status();
            if status != StreamStatus::Ok && !open.reported {
                open.reported = true;
                notices.push(DeviceNotice::StreamBroken {
                    direction,
                    device: open.stream.device().clone(),
                    status,
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::virtual_device::VirtualBackend;
    use super::super::{DeviceId, DeviceList};
    use super::*;

    fn two_devices(backend: &VirtualBackend, direction: Direction) {
        backend.set_devices(
            direction,
            DeviceList {
                devices: vec![
                    DeviceInfo::new("a", "First"),
                    DeviceInfo::new("b", "Second"),
                ],
                default: Some(DeviceId::new("a")),
            },
        );
    }

    fn specific(id: &str) -> DeviceChoice {
        DeviceChoice::Specific(DeviceId::new(id))
    }

    fn manager() -> (VirtualBackend, DeviceManager<VirtualBackend>) {
        let backend = VirtualBackend::null();
        two_devices(&backend, Direction::Capture);
        two_devices(&backend, Direction::Playback);
        (backend.clone(), DeviceManager::new(backend))
    }

    #[test]
    fn the_default_devices_open_and_start() {
        let (backend, mut manager) = manager();
        let capture = manager.switch_capture(DeviceChoice::Default);
        let playback = manager.switch_playback(DeviceChoice::Default);
        let (Switch::Switched(mut capture), Switch::Switched(mut playback)) = (capture, playback)
        else {
            panic!("both devices open");
        };
        assert_eq!(
            manager.device(Direction::Capture).map(|d| d.name.as_str()),
            Some("First")
        );
        manager.start().expect("start");
        assert!(manager.running());
        assert!(playback.samples.write_all(&[0.0; 960]));
        backend.advance(480);
        assert_eq!(capture.samples.available(), 480);
        manager.stop();
        capture.samples.discard();
        backend.advance(480);
        assert_eq!(capture.samples.available(), 0);
    }

    #[test]
    fn asking_for_the_device_in_use_changes_nothing() {
        let (backend, mut manager) = manager();
        assert!(manager.switch_capture(specific("b")).applied());
        assert!(matches!(
            manager.switch_capture(specific("b")),
            Switch::Unchanged
        ));
        assert_eq!(backend.opened(Direction::Capture), 1);
    }

    #[test]
    fn an_unknown_device_is_refused_before_anything_is_touched() {
        let (backend, mut manager) = manager();
        assert!(manager.switch_playback(DeviceChoice::Default).applied());
        let refused = manager.switch_playback(specific("nowhere"));
        assert!(matches!(
            refused,
            Switch::Rejected(DeviceError::NotFound(_))
        ));
        assert!(!refused.applied());
        assert_eq!(backend.opened(Direction::Playback), 1);
        assert_eq!(manager.choice(Direction::Playback), &DeviceChoice::Default);
        assert!(manager.device(Direction::Playback).is_some());
    }

    #[test]
    fn a_device_that_fails_brings_the_previous_one_back() {
        let (backend, mut manager) = manager();
        assert!(manager.switch_capture(specific("a")).applied());
        manager.start().expect("start");
        backend.set_failing(&DeviceId::new("b"), true);
        let Switch::Restored { error, mut end } = manager.switch_capture(specific("b")) else {
            panic!("the first device comes back");
        };
        assert!(matches!(error, DeviceError::Backend(_)));
        assert_eq!(manager.choice(Direction::Capture), &specific("a"));
        assert_eq!(
            manager.device(Direction::Capture).map(|d| d.name.as_str()),
            Some("First")
        );
        // The stream that came back is started, like the one before.
        backend.advance(480);
        assert_eq!(end.samples.available(), 480);
        end.samples.discard();
    }

    #[test]
    fn when_nothing_opens_the_direction_is_left_without_a_stream() {
        let (backend, mut manager) = manager();
        assert!(manager.switch_playback(specific("a")).applied());
        backend.set_failing(&DeviceId::new("a"), true);
        backend.set_failing(&DeviceId::new("b"), true);
        assert!(matches!(
            manager.switch_playback(specific("b")),
            Switch::Failed { .. }
        ));
        assert!(manager.device(Direction::Playback).is_none());
        assert_eq!(manager.choice(Direction::Playback), &specific("a"));
        // Once the device works again it can be opened.
        backend.set_failing(&DeviceId::new("a"), false);
        assert!(manager.switch_playback(specific("a")).applied());
    }

    #[test]
    fn a_first_open_that_fails_is_just_refused() {
        let (backend, mut manager) = manager();
        backend.set_failing(&DeviceId::new("a"), true);
        assert!(matches!(
            manager.switch_capture(DeviceChoice::Default),
            Switch::Rejected(DeviceError::Backend(_))
        ));
        assert!(manager.device(Direction::Capture).is_none());
    }

    #[test]
    fn only_the_direction_that_changes_is_reopened() {
        let (backend, mut manager) = manager();
        assert!(manager.switch_capture(DeviceChoice::Default).applied());
        assert!(manager.switch_playback(DeviceChoice::Default).applied());
        assert!(manager.switch_capture(specific("b")).applied());
        assert_eq!(backend.opened(Direction::Capture), 2);
        assert_eq!(backend.opened(Direction::Playback), 1);
    }

    #[test]
    fn poll_reports_devices_and_a_broken_stream_once() {
        let (backend, mut manager) = manager();
        assert!(manager.switch_capture(specific("b")).applied());
        let mut notices = Vec::new();
        manager.poll(&mut notices);
        assert!(notices.is_empty(), "the first listing is the base");

        // The second device is unplugged while in use.
        backend.set_devices(
            Direction::Capture,
            DeviceList {
                devices: vec![DeviceInfo::new("a", "First")],
                default: Some(DeviceId::new("a")),
            },
        );
        manager.poll(&mut notices);
        assert_eq!(
            notices,
            [
                DeviceNotice::Devices(DeviceEvent::Removed {
                    direction: Direction::Capture,
                    device: DeviceInfo::new("b", "Second"),
                }),
                DeviceNotice::StreamBroken {
                    direction: Direction::Capture,
                    device: DeviceInfo::new("b", "Second"),
                    status: StreamStatus::Lost,
                },
            ]
        );
        notices.clear();
        manager.poll(&mut notices);
        assert!(notices.is_empty());

        // The caller falls back to the default device.
        manager.close(Direction::Capture);
        assert!(manager.switch_capture(DeviceChoice::Default).applied());
        assert_eq!(
            manager.device(Direction::Capture).map(|d| d.name.as_str()),
            Some("First")
        );
    }

    #[test]
    fn a_default_device_that_changes_invalidates_the_stream() {
        let (backend, mut manager) = manager();
        assert!(manager.switch_playback(DeviceChoice::Default).applied());
        let mut notices = Vec::new();
        manager.poll(&mut notices);
        backend.set_devices(
            Direction::Playback,
            DeviceList {
                devices: vec![
                    DeviceInfo::new("a", "First"),
                    DeviceInfo::new("b", "Second"),
                ],
                default: Some(DeviceId::new("b")),
            },
        );
        backend.set_stream_status(Direction::Playback, StreamStatus::Invalidated);
        manager.poll(&mut notices);
        assert_eq!(
            notices,
            [
                DeviceNotice::Devices(DeviceEvent::DefaultChanged {
                    direction: Direction::Playback,
                    default: Some(DeviceId::new("b")),
                }),
                DeviceNotice::StreamBroken {
                    direction: Direction::Playback,
                    device: DeviceInfo::new("a", "First"),
                    status: StreamStatus::Invalidated,
                },
            ]
        );
        // Following the default: close and open the default again.
        manager.close(Direction::Playback);
        assert!(manager.switch_playback(DeviceChoice::Default).applied());
        assert_eq!(
            manager.device(Direction::Playback).map(|d| d.name.as_str()),
            Some("Second")
        );
    }
}
