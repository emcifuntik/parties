//! What the audio thread says while somebody chooses a device, and while
//! something more important has the sound of a phone.

use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use core::time::Duration;
use std::sync::{Arc, mpsc};
use std::time::Instant;

use parties_audio::device::virtual_device::VirtualBackend;
use parties_audio::device::{
    AudioBackend, CaptureStream, DeviceChoice, DeviceError, DeviceId, DeviceInfo, DeviceList,
    Direction, PlaybackStream, StreamStatus,
};
use parties_store::settings::VoiceSettings;

use super::super::host::AudioHost;
use super::super::service::{AudioService, Wish};
use super::super::{AudioState, DeviceProblem};

/// How long a step may take.
const STEP: Duration = Duration::from_secs(10);

/// Devices whose list of the microphones is read until the test lets
/// it go on.
struct SlowList {
    devices: VirtualBackend,
    reading: mpsc::Sender<()>,
    go_on: mpsc::Receiver<()>,
}

impl AudioBackend for SlowList {
    fn devices(&self, direction: Direction) -> Result<DeviceList, DeviceError> {
        if direction == Direction::Capture && self.reading.send(()).is_ok() {
            // An error means that the test is over.
            let _ = self.go_on.recv_timeout(STEP);
        }
        self.devices.devices(direction)
    }

    fn open_capture(&mut self, choice: &DeviceChoice) -> Result<CaptureStream, DeviceError> {
        self.devices.open_capture(choice)
    }

    fn open_playback(&mut self, choice: &DeviceChoice) -> Result<PlaybackStream, DeviceError> {
        self.devices.open_playback(choice)
    }
}

#[test]
fn a_device_chosen_while_the_list_is_read_stays_chosen() {
    let devices = VirtualBackend::null();
    let headset = DeviceId::new("headset");
    devices.set_devices(
        Direction::Capture,
        DeviceList {
            devices: vec![
                DeviceInfo::new("desk", "Desk microphone"),
                DeviceInfo::new("headset", "Headset"),
            ],
            default: Some(DeviceId::new("desk")),
        },
    );
    let (reading, list_is_read) = mpsc::channel();
    let (let_go_on, go_on) = mpsc::channel();
    let service = AudioService::new(
        &VoiceSettings::default(),
        Box::new(move || {
            AudioHost::devices(SlowList {
                devices,
                reading,
                go_on,
            })
        }),
    );

    service.refresh_devices();
    list_is_read.recv_timeout(STEP).expect("the list is read");
    service.set_device(Direction::Capture, Wish::Device(headset.clone()));
    let_go_on.send(()).expect("the audio thread waits");

    let state = until(&service, |state| state.input.devices.len() == 2);
    assert_eq!(state.input.choice, DeviceChoice::Specific(headset));
}

#[test]
fn an_interrupted_device_opens_again_by_itself() {
    let devices = VirtualBackend::null();
    let of_the_service = devices.clone();
    let service = AudioService::new(
        &VoiceSettings::default(),
        Box::new(move || AudioHost::devices(of_the_service)),
    );
    service.set_monitoring(true);
    until(&service, |state| state.input.active.is_some());

    // The system breaks the stream, and refuses the next.
    devices.withhold_microphone(Some(DeviceError::Interrupted));
    devices.set_stream_status(Direction::Capture, StreamStatus::Invalidated);
    let state = until(&service, |state| state.input.active.is_none());
    assert_eq!(
        state.input.problem,
        Some(DeviceProblem::Unavailable(DeviceError::Interrupted))
    );

    // Nobody chooses anything, and no device came or went.
    devices.withhold_microphone(None);
    let state = until(&service, |state| state.input.active.is_some());
    assert_eq!(state.input.problem, None);
}

/// Devices whose system says something all the time, once it began.
struct Talkative {
    devices: VirtualBackend,
    talks: Arc<AtomicBool>,
    /// How often the microphones were listed.
    lists: Arc<AtomicU32>,
}

impl AudioBackend for Talkative {
    fn devices(&self, direction: Direction) -> Result<DeviceList, DeviceError> {
        if direction == Direction::Capture {
            self.lists.fetch_add(1, Ordering::Relaxed);
        }
        self.devices.devices(direction)
    }

    fn open_capture(&mut self, choice: &DeviceChoice) -> Result<CaptureStream, DeviceError> {
        self.devices.open_capture(choice)
    }

    fn open_playback(&mut self, choice: &DeviceChoice) -> Result<PlaybackStream, DeviceError> {
        self.devices.open_playback(choice)
    }

    fn has_news(&self) -> bool {
        self.talks.load(Ordering::Relaxed)
    }
}

#[test]
fn news_of_the_system_does_not_wait_for_the_next_poll() {
    let devices = VirtualBackend::null();
    devices.withhold_microphone(Some(DeviceError::Awaited));
    let (talks, lists) = (Arc::default(), Arc::default());
    let of_the_service = Talkative {
        devices: devices.clone(),
        talks: Arc::clone(&talks),
        lists: Arc::clone(&lists),
    };
    let service = AudioService::new(
        &VoiceSettings::default(),
        Box::new(move || AudioHost::devices(of_the_service)),
    );
    service.set_monitoring(true);
    let awaited = Some(DeviceProblem::Unavailable(DeviceError::Awaited));
    until(&service, |state| state.input.problem == awaited);

    devices.withhold_microphone(None);
    talks.store(true, Ordering::Relaxed);
    until(&service, |state| state.input.active.is_some());
    // As many polls would take longer than a step may.
    let enough = lists.load(Ordering::Relaxed) + 2 * STEP.as_secs() as u32;
    let state = until(&service, |_| lists.load(Ordering::Relaxed) >= enough);
    // The worker had no time for a step between two of them, and is no less
    // alive for it.
    assert_eq!(state.fault, None);
    assert!(state.running);
}

/// The state of the service once it is as `wanted`.
fn until(service: &AudioService, wanted: impl Fn(&AudioState) -> bool) -> Arc<AudioState> {
    let deadline = Instant::now() + STEP;
    loop {
        let state = Arc::clone(&service.state().borrow());
        if wanted(&state) {
            return state;
        }
        assert!(Instant::now() < deadline, "it never came: {state:?}");
        std::thread::sleep(Duration::from_millis(1));
    }
}
