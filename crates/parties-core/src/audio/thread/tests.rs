//! What the audio thread says while somebody chooses a device.

use core::time::Duration;
use std::sync::mpsc;
use std::time::Instant;

use parties_audio::device::virtual_device::VirtualBackend;
use parties_audio::device::{
    AudioBackend, CaptureStream, DeviceChoice, DeviceError, DeviceId, DeviceInfo, DeviceList,
    Direction, PlaybackStream,
};
use parties_store::settings::VoiceSettings;

use super::super::host::AudioHost;
use super::super::service::{AudioService, Wish};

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

    let deadline = Instant::now() + STEP;
    let state = loop {
        let state = service.state().borrow().clone();
        if state.input.devices.len() == 2 {
            break state;
        }
        assert!(Instant::now() < deadline, "the devices were never listed");
        std::thread::sleep(Duration::from_millis(1));
    };
    assert_eq!(state.input.choice, DeviceChoice::Specific(headset));
}
