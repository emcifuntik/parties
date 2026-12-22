//! Devices without hardware: the null device and the loopback device.
//!
//! - The **null** device captures silence, or whatever a test feeds it
//!   ([`VirtualBackend::feed_capture`]), and throws away what is played.
//! - The **loopback** device captures what was played, mixed to mono, one
//!   device period later: a cable from the speakers to the microphone.
//!
//! Neither has a clock. Time passes when [`VirtualBackend::advance`] is
//! called: it does what the callbacks of a real device do for that many
//! frames, through the same rings, and so a test decides exactly when a
//! device asks for sound. A `VirtualBackend` is a handle: clones share the
//! devices, so a test keeps one while the engine owns another.
//!
//! The list of devices can be changed and a device can be made to fail,
//! to test selection, fallback and recovery without unplugging anything.
//!
//! The devices sit behind a mutex, which the "callbacks" of `advance`
//! take. That is fine here and nowhere else: the caller of `advance` is a
//! test or a headless client, not an audio thread of the system.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use super::{
    AudioBackend, AudioStream, CaptureStream, DeviceChoice, DeviceError, DeviceId, DeviceInfo,
    DeviceList, Direction, PlaybackStream, StreamHealth, StreamStatus, ring_capacity,
};
use crate::constants::SAMPLE_RATE;
use crate::ring::{SampleConsumer, SampleProducer, sample_ring};

/// The most samples a test can queue for the microphone of a null device:
/// one minute at 48 kHz.
pub const MAX_FED_SAMPLES: usize = 48_000 * 60;

/// The most frames a virtual device keeps of what was played, when asked
/// to record: one minute at 48 kHz.
pub const MAX_RECORDED_FRAMES: usize = 48_000 * 60;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Null,
    Loopback,
}

struct OpenCapture {
    producer: SampleProducer,
    health: Arc<StreamHealth>,
    running: Arc<AtomicBool>,
    device: DeviceId,
}

struct OpenPlayback {
    consumer: SampleConsumer,
    health: Arc<StreamHealth>,
    running: Arc<AtomicBool>,
    device: DeviceId,
}

struct Shared {
    mode: Mode,
    capture_rate: u32,
    playback_rate: u32,
    capture_devices: DeviceList,
    playback_devices: DeviceList,
    /// Devices that refuse to open.
    failing: Vec<DeviceId>,
    /// Why no microphone may be opened.
    withheld: Option<DeviceError>,
    capture: Option<OpenCapture>,
    playback: Option<OpenPlayback>,
    /// Samples a test queued for the microphone.
    fed: VecDeque<f32>,
    /// What was played, when recording is on: interleaved stereo.
    record: bool,
    recorded: Vec<f32>,
    /// What the loopback carries from the last period: mono.
    cable: Vec<f32>,
    opened: [u32; 2],
}

/// The null device or the loopback device. See the module documentation.
#[derive(Clone)]
pub struct VirtualBackend {
    shared: Arc<Mutex<Shared>>,
}

impl core::fmt::Debug for VirtualBackend {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let shared = self.lock();
        f.debug_struct("VirtualBackend")
            .field("mode", &shared.mode)
            .field("capture_open", &shared.capture.is_some())
            .field("playback_open", &shared.playback.is_some())
            .finish_non_exhaustive()
    }
}

struct VirtualStream {
    device: DeviceInfo,
    health: Arc<StreamHealth>,
    running: Arc<AtomicBool>,
    direction: Direction,
    shared: Arc<Mutex<Shared>>,
}

impl AudioStream for VirtualStream {
    fn device(&self) -> &DeviceInfo {
        &self.device
    }

    fn start(&mut self) -> Result<(), DeviceError> {
        if self.health.status() != StreamStatus::Ok {
            return Err(DeviceError::NotFound(self.device.id.clone()));
        }
        self.running.store(true, Ordering::Relaxed);
        Ok(())
    }

    fn stop(&mut self) -> Result<(), DeviceError> {
        self.running.store(false, Ordering::Relaxed);
        Ok(())
    }

    fn health(&self) -> &Arc<StreamHealth> {
        &self.health
    }
}

impl Drop for VirtualStream {
    fn drop(&mut self) {
        let mut shared = self.shared.lock().unwrap_or_else(PoisonError::into_inner);
        // Close the device, unless a newer stream has taken its place.
        match self.direction {
            Direction::Capture => {
                if shared
                    .capture
                    .as_ref()
                    .is_some_and(|open| Arc::ptr_eq(&open.health, &self.health))
                {
                    shared.capture = None;
                }
            }
            Direction::Playback => {
                if shared
                    .playback
                    .as_ref()
                    .is_some_and(|open| Arc::ptr_eq(&open.health, &self.health))
                {
                    shared.playback = None;
                }
            }
        }
    }
}

impl VirtualBackend {
    fn with_mode(mode: Mode) -> Self {
        let capture_devices = DeviceList {
            devices: vec![DeviceInfo::new("virtual-capture", "Virtual microphone")],
            default: Some(DeviceId::new("virtual-capture")),
        };
        let playback_devices = DeviceList {
            devices: vec![DeviceInfo::new("virtual-playback", "Virtual speakers")],
            default: Some(DeviceId::new("virtual-playback")),
        };
        Self {
            shared: Arc::new(Mutex::new(Shared {
                mode,
                capture_rate: SAMPLE_RATE,
                playback_rate: SAMPLE_RATE,
                capture_devices,
                playback_devices,
                failing: Vec::new(),
                withheld: None,
                capture: None,
                playback: None,
                fed: VecDeque::new(),
                record: false,
                recorded: Vec::new(),
                cable: Vec::new(),
                opened: [0; 2],
            })),
        }
    }

    /// The null device: silence in, nothing out.
    #[must_use]
    pub fn null() -> Self {
        Self::with_mode(Mode::Null)
    }

    /// The loopback device: what is played comes back as capture.
    #[must_use]
    pub fn loopback() -> Self {
        Self::with_mode(Mode::Loopback)
    }

    fn lock(&self) -> MutexGuard<'_, Shared> {
        self.shared.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Sets the rates the devices run at; streams opened afterwards use
    /// them. A new backend runs both at 48 kHz. The loopback carries
    /// frames one to one, so it wants both rates equal.
    pub fn set_rates(&self, capture_rate: u32, playback_rate: u32) {
        let mut shared = self.lock();
        shared.capture_rate = capture_rate;
        shared.playback_rate = playback_rate;
    }

    /// Replaces the list of devices of a direction, as if devices were
    /// plugged in or out. An open stream on a device that is no longer
    /// listed is marked lost.
    pub fn set_devices(&self, direction: Direction, list: DeviceList) {
        let mut shared = self.lock();
        match direction {
            Direction::Capture => {
                if let Some(open) = &shared.capture
                    && !list.contains(&open.device)
                {
                    open.health.set_status(StreamStatus::Lost);
                }
                shared.capture_devices = list;
            }
            Direction::Playback => {
                if let Some(open) = &shared.playback
                    && !list.contains(&open.device)
                {
                    open.health.set_status(StreamStatus::Lost);
                }
                shared.playback_devices = list;
            }
        }
    }

    /// Makes a device refuse to open, or take it again.
    pub fn set_failing(&self, device: &DeviceId, failing: bool) {
        let mut shared = self.lock();
        shared.failing.retain(|id| id != device);
        if failing {
            shared.failing.push(device.clone());
        }
    }

    /// Refuses every microphone with an error, as a system does that waits
    /// for the word of its user, or takes them again.
    pub fn withhold_microphone(&self, why: Option<DeviceError>) {
        self.lock().withheld = why;
    }

    /// Marks the open stream of a direction with a state, as the system
    /// would when the default device changes under it.
    pub fn set_stream_status(&self, direction: Direction, status: StreamStatus) {
        let shared = self.lock();
        let health = match direction {
            Direction::Capture => shared.capture.as_ref().map(|open| &open.health),
            Direction::Playback => shared.playback.as_ref().map(|open| &open.health),
        };
        if let Some(health) = health {
            health.set_status(status);
        }
    }

    /// How many streams of a direction were opened so far.
    #[must_use]
    pub fn opened(&self, direction: Direction) -> u32 {
        self.lock().opened[direction as usize]
    }

    /// Queues samples for the microphone of the null device: mono, at the
    /// capture rate. They are captured before silence is. At most
    /// [`MAX_FED_SAMPLES`] are kept; returns how many were taken.
    pub fn feed_capture(&self, samples: &[f32]) -> usize {
        let mut shared = self.lock();
        let room = MAX_FED_SAMPLES.saturating_sub(shared.fed.len());
        let count = samples.len().min(room);
        shared.fed.extend(&samples[..count]);
        count
    }

    /// Starts or stops keeping what is played, up to
    /// [`MAX_RECORDED_FRAMES`] frames.
    pub fn record_playback(&self, record: bool) {
        self.lock().record = record;
    }

    /// Takes what was played since the last call: interleaved stereo at
    /// the playback rate.
    #[must_use]
    pub fn take_played(&self) -> Vec<f32> {
        core::mem::take(&mut self.lock().recorded)
    }

    /// Lets `frames` frames of time pass on both devices: what the
    /// callbacks of real devices would do in that time. The playback
    /// device takes that many frames from its ring, and plays silence for
    /// what is missing; the capture device puts that many samples into its
    /// ring. A stream that is closed, stopped or lost does nothing.
    pub fn advance(&self, frames: usize) {
        let mut guard = self.lock();
        let shared = &mut *guard;

        // Playback first: the loopback captures what was just played.
        let mut played = core::mem::take(&mut shared.cable);
        played.clear();
        if let Some(open) = &mut shared.playback
            && open.running.load(Ordering::Relaxed)
            && open.health.status() == StreamStatus::Ok
        {
            open.health.note_callback();
            let record = shared.record;
            let recorded = &mut shared.recorded;
            let got = open.consumer.read_stereo_frames(frames, |_, left, right| {
                played.push((left + right) * 0.5);
                if record && recorded.len() < MAX_RECORDED_FRAMES * 2 {
                    recorded.push(left);
                    recorded.push(right);
                }
            });
            if got < frames {
                open.consumer.note_underflow((frames - got) * 2);
                open.health.note_xrun();
                if record {
                    let missing = (frames - got) * 2;
                    let room = (MAX_RECORDED_FRAMES * 2).saturating_sub(recorded.len());
                    recorded.extend(core::iter::repeat_n(0.0, missing.min(room)));
                }
            }
        }
        played.resize(frames, 0.0);

        if let Some(open) = &mut shared.capture
            && open.running.load(Ordering::Relaxed)
            && open.health.status() == StreamStatus::Ok
        {
            open.health.note_callback();
            let fed = &mut shared.fed;
            let mode = shared.mode;
            let samples = played.iter().map(|&looped| match mode {
                Mode::Loopback => looped,
                Mode::Null => fed.pop_front().unwrap_or(0.0),
            });
            open.producer.write_from_iter(frames, samples);
        }
        shared.cable = played;
    }

    fn resolve(
        list: &DeviceList,
        direction: Direction,
        choice: &DeviceChoice,
        failing: &[DeviceId],
    ) -> Result<DeviceInfo, DeviceError> {
        let id = match choice {
            DeviceChoice::Default => list
                .default
                .as_ref()
                .ok_or(DeviceError::NoDevice(direction))?,
            DeviceChoice::Specific(id) => id,
        };
        let device = list
            .devices
            .iter()
            .find(|device| &device.id == id)
            .ok_or_else(|| DeviceError::NotFound(id.clone()))?;
        if failing.contains(id) {
            return Err(DeviceError::Backend(format!(
                "{} refuses to open",
                device.name
            )));
        }
        Ok(device.clone())
    }
}

impl AudioBackend for VirtualBackend {
    fn devices(&self, direction: Direction) -> Result<DeviceList, DeviceError> {
        let shared = self.lock();
        Ok(match direction {
            Direction::Capture => shared.capture_devices.clone(),
            Direction::Playback => shared.playback_devices.clone(),
        })
    }

    fn open_capture(&mut self, choice: &DeviceChoice) -> Result<CaptureStream, DeviceError> {
        let mut shared = self.lock();
        if let Some(why) = &shared.withheld {
            return Err(why.clone());
        }
        let device = Self::resolve(
            &shared.capture_devices,
            Direction::Capture,
            choice,
            &shared.failing,
        )?;
        let sample_rate = shared.capture_rate;
        let (producer, consumer) = sample_ring(ring_capacity(sample_rate, 1));
        let health = Arc::new(StreamHealth::default());
        let running = Arc::new(AtomicBool::new(false));
        shared.capture = Some(OpenCapture {
            producer,
            health: Arc::clone(&health),
            running: Arc::clone(&running),
            device: device.id.clone(),
        });
        shared.opened[Direction::Capture as usize] += 1;
        Ok(CaptureStream {
            stream: Box::new(VirtualStream {
                device,
                health,
                running,
                direction: Direction::Capture,
                shared: Arc::clone(&self.shared),
            }),
            samples: consumer,
            sample_rate,
        })
    }

    fn open_playback(&mut self, choice: &DeviceChoice) -> Result<PlaybackStream, DeviceError> {
        let mut shared = self.lock();
        let device = Self::resolve(
            &shared.playback_devices,
            Direction::Playback,
            choice,
            &shared.failing,
        )?;
        let sample_rate = shared.playback_rate;
        let (producer, consumer) = sample_ring(ring_capacity(sample_rate, 2));
        let health = Arc::new(StreamHealth::default());
        let running = Arc::new(AtomicBool::new(false));
        shared.playback = Some(OpenPlayback {
            consumer,
            health: Arc::clone(&health),
            running: Arc::clone(&running),
            device: device.id.clone(),
        });
        shared.opened[Direction::Playback as usize] += 1;
        Ok(PlaybackStream {
            stream: Box::new(VirtualStream {
                device,
                health,
                running,
                direction: Direction::Playback,
                shared: Arc::clone(&self.shared),
            }),
            samples: producer,
            sample_rate,
            // No callbacks: a test decides how much is taken when.
            period_frames: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_null_device_captures_silence_and_swallows_playback() {
        let mut backend = VirtualBackend::null();
        let mut capture = backend
            .open_capture(&DeviceChoice::Default)
            .expect("capture");
        let mut playback = backend
            .open_playback(&DeviceChoice::Default)
            .expect("playback");
        assert_eq!(capture.sample_rate, 48_000);
        assert_eq!(capture.stream.device().name, "Virtual microphone");

        // Nothing moves before the streams are started.
        backend.advance(480);
        assert_eq!(capture.samples.available(), 0);

        capture.stream.start().expect("start");
        playback.stream.start().expect("start");
        assert!(playback.samples.write_all(&[0.5; 960]));
        backend.advance(480);
        assert_eq!(playback.samples.queued(), 0);
        let mut block = [1.0_f32; 480];
        assert_eq!(capture.samples.read(&mut block), 480);
        assert_eq!(block, [0.0; 480]);
        assert_eq!(capture.stream.health().callbacks(), 1);

        capture.stream.stop().expect("stop");
        backend.advance(480);
        assert_eq!(capture.samples.available(), 0);
    }

    #[test]
    fn the_null_device_captures_what_a_test_feeds_it() {
        let mut backend = VirtualBackend::null();
        let mut capture = backend
            .open_capture(&DeviceChoice::Default)
            .expect("capture");
        capture.stream.start().expect("start");
        assert_eq!(backend.feed_capture(&[0.1, 0.2, 0.3]), 3);
        backend.advance(5);
        let mut block = [9.0_f32; 5];
        assert_eq!(capture.samples.read(&mut block), 5);
        assert_eq!(block, [0.1, 0.2, 0.3, 0.0, 0.0]);
    }

    #[test]
    fn the_loopback_device_captures_what_was_played() {
        let mut backend = VirtualBackend::loopback();
        backend.record_playback(true);
        let mut capture = backend
            .open_capture(&DeviceChoice::Default)
            .expect("capture");
        let mut playback = backend
            .open_playback(&DeviceChoice::Default)
            .expect("playback");
        capture.stream.start().expect("start");
        playback.stream.start().expect("start");
        // Three stereo frames; the device asks for four.
        assert!(
            playback
                .samples
                .write_all(&[0.2, 0.4, -0.5, -0.5, 1.0, 0.0])
        );
        backend.advance(4);
        let mut block = [9.0_f32; 4];
        assert_eq!(capture.samples.read(&mut block), 4);
        assert_eq!(block, [0.3, -0.5, 0.5, 0.0]);
        assert_eq!(
            backend.take_played(),
            [0.2, 0.4, -0.5, -0.5, 1.0, 0.0, 0.0, 0.0]
        );
        assert!(backend.take_played().is_empty());
        // The missing frame was an underrun of the playback device.
        assert_eq!(playback.stream.health().xruns(), 1);
        assert_eq!(playback.samples.stats().underflow(), 2);
    }

    #[test]
    fn devices_can_be_listed_chosen_refused_and_lost() {
        let mut backend = VirtualBackend::null();
        let devices = DeviceList {
            devices: vec![
                DeviceInfo::new("a", "Microphone"),
                DeviceInfo::new("b", "Headset"),
            ],
            default: Some(DeviceId::new("a")),
        };
        backend.set_devices(Direction::Capture, devices.clone());
        assert_eq!(backend.devices(Direction::Capture), Ok(devices));

        let headset = DeviceChoice::Specific(DeviceId::new("b"));
        let mut stream = backend.open_capture(&headset).expect("the headset");
        assert_eq!(stream.stream.device().name, "Headset");
        assert_eq!(backend.opened(Direction::Capture), 1);

        assert!(matches!(
            backend.open_capture(&DeviceChoice::Specific(DeviceId::new("z"))),
            Err(DeviceError::NotFound(_))
        ));
        backend.set_failing(&DeviceId::new("a"), true);
        assert!(matches!(
            backend.open_capture(&DeviceChoice::Default),
            Err(DeviceError::Backend(_))
        ));
        backend.set_failing(&DeviceId::new("a"), false);
        assert!(backend.open_capture(&DeviceChoice::Default).is_ok());

        // Unplug everything: the open stream is lost and nothing opens.
        let mut stream2 = backend.open_capture(&headset).expect("the headset");
        backend.set_devices(Direction::Capture, DeviceList::default());
        assert_eq!(stream2.stream.health().status(), StreamStatus::Lost);
        assert!(stream2.stream.start().is_err());
        assert_eq!(
            backend.open_capture(&DeviceChoice::Default).err(),
            Some(DeviceError::NoDevice(Direction::Capture))
        );
        // The first stream of the headset was replaced, not lost.
        assert_eq!(stream.stream.health().status(), StreamStatus::Ok);
        assert!(stream.stream.stop().is_ok());
    }

    #[test]
    fn a_device_runs_at_the_rate_it_is_given() {
        let mut backend = VirtualBackend::null();
        backend.set_rates(44_100, 96_000);
        let capture = backend
            .open_capture(&DeviceChoice::Default)
            .expect("capture");
        let playback = backend
            .open_playback(&DeviceChoice::Default)
            .expect("playback");
        assert_eq!(capture.sample_rate, 44_100);
        assert_eq!(capture.samples.capacity(), 4_410);
        assert_eq!(playback.sample_rate, 96_000);
        assert_eq!(playback.samples.capacity(), 19_200);
    }
}
