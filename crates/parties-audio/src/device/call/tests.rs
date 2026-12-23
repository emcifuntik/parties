//! The rules of a call, on a phone that only notes what it is told.

use std::sync::{Mutex, MutexGuard};
use std::time::Instant;

use super::*;

/// Longer than any test runs: a call nobody holds ends only when the router
/// goes.
pub(super) const NEVER: Duration = Duration::from_secs(3_600);
/// So short that a test can wait for it.
pub(super) const SOON: Duration = Duration::from_millis(20);

/// A phone: its devices, its answers, and what was done to it.
pub(super) struct Phone {
    pub(super) access: MicrophoneAccess,
    devices: CallDevices,
    state: CallState,
    pub(super) says_no_state: bool,
    refuses_the_call: bool,
    refuses_the_route: bool,
    done: Vec<String>,
}

#[derive(Clone)]
pub(super) struct Handle(Arc<Mutex<Phone>>);

impl CallAudio for Handle {
    fn microphone(&self) -> Result<MicrophoneAccess, DeviceError> {
        Ok(self.phone().access)
    }

    fn devices(&self) -> Result<CallDevices, DeviceError> {
        Ok(self.phone().devices.clone())
    }

    fn state(&self) -> Result<CallState, DeviceError> {
        let phone = self.phone();
        if phone.says_no_state {
            return Err(refused());
        }
        Ok(phone.state)
    }

    fn begin(&self) -> Result<(), DeviceError> {
        let mut phone = self.phone();
        if phone.refuses_the_call {
            return Err(refused());
        }
        phone.done.push("begin".to_owned());
        Ok(())
    }

    fn choose(&self, device: &CallDevice) -> Result<(), DeviceError> {
        let mut phone = self.phone();
        if phone.refuses_the_route {
            return Err(refused());
        }
        phone.done.push(device.info().id.0);
        Ok(())
    }

    fn end(&self) {
        self.phone().done.push("end".to_owned());
    }
}

fn refused() -> DeviceError {
    DeviceError::Backend("the phone refuses".to_owned())
}

fn device(handle: i32, kind: CallDeviceKind, name: &str) -> CallDevice {
    CallDevice {
        handle,
        kind,
        name: name.to_owned(),
    }
}

/// The speaker (1) and the earpiece (2) of a phone, and `more`.
pub(super) fn phone_with(more: &[CallDevice], current: Option<i32>) -> CallDevices {
    let mut devices = vec![
        device(2, CallDeviceKind::Earpiece, "Phone 9"),
        device(1, CallDeviceKind::Speaker, "Phone 9"),
    ];
    devices.extend_from_slice(more);
    CallDevices { devices, current }
}

pub(super) fn router(devices: CallDevices) -> (CallRouter, Handle) {
    lingering(devices, NEVER)
}

pub(super) fn lingering(devices: CallDevices, linger: Duration) -> (CallRouter, Handle) {
    let phone = Handle(Arc::new(Mutex::new(Phone {
        access: MicrophoneAccess::Granted,
        devices,
        state: CallState::default(),
        says_no_state: false,
        refuses_the_call: false,
        refuses_the_route: false,
        done: Vec::new(),
    })));
    (CallRouter::lingering(phone.clone(), linger), phone)
}

impl Handle {
    /// What was done since this was last asked.
    pub(super) fn done(&self) -> Vec<String> {
        core::mem::take(&mut self.phone().done)
    }

    pub(super) fn phone(&self) -> MutexGuard<'_, Phone> {
        self.0.lock().expect("no test panics with the lock")
    }

    /// The system says something else of the call from now on.
    pub(super) fn interrupt(&self, state: CallState) {
        self.phone().state = state;
    }

    /// What was done up to and with the end of the call.
    pub(super) fn done_with_the_end(&self) -> Vec<String> {
        let started = Instant::now();
        while self.phone().done.last().is_none_or(|last| last != "end") {
            assert!(started.elapsed().as_secs() < 30, "the call did not end");
            std::thread::sleep(Duration::from_millis(1));
        }
        self.done()
    }
}

fn specific(id: &str) -> DeviceChoice {
    DeviceChoice::Specific(super::super::DeviceId::new(id))
}

fn default_kind(devices: &CallDevices) -> Option<CallDeviceKind> {
    devices.default_device().map(|device| device.kind)
}

#[test]
fn without_a_headset_a_call_is_on_the_loudspeaker() {
    // The system would take the earpiece for a call.
    assert_eq!(
        default_kind(&phone_with(&[], Some(2))),
        Some(CallDeviceKind::Speaker)
    );
    let something = device(5, CallDeviceKind::Other, "Dock");
    assert_eq!(
        default_kind(&phone_with(&[something], Some(5))),
        Some(CallDeviceKind::Speaker)
    );
}

#[test]
fn a_connected_headset_is_taken_before_the_loudspeaker() {
    for kind in HEADSETS {
        let devices = phone_with(&[device(7, kind, "Mine")], Some(1));
        assert_eq!(default_kind(&devices), Some(kind));
    }
}

#[test]
fn of_several_headsets_the_one_in_use_is_taken() {
    let headsets = [
        device(3, CallDeviceKind::HearingAid, "Ear"),
        device(4, CallDeviceKind::Wired, ""),
        device(5, CallDeviceKind::Bluetooth, "Buds"),
    ];
    let default = |current| default_kind(&phone_with(&headsets, current));
    assert_eq!(default(Some(4)), Some(CallDeviceKind::Wired));
    assert_eq!(default(Some(3)), Some(CallDeviceKind::HearingAid));
    // None is in use, or one that is gone.
    assert_eq!(default(Some(2)), Some(CallDeviceKind::Bluetooth));
    assert_eq!(default(Some(99)), Some(CallDeviceKind::Bluetooth));
    assert_eq!(default(None), Some(CallDeviceKind::Bluetooth));
}

#[test]
fn the_earpiece_is_never_taken_by_itself() {
    let earpiece = CallDevices {
        devices: vec![device(2, CallDeviceKind::Earpiece, "")],
        current: Some(2),
    };
    assert_eq!(earpiece.default_device(), None);
    let (mut router, phone) = router(earpiece);
    assert_eq!(
        router.enter_playback(&DeviceChoice::Default).err(),
        Some(DeviceError::NoDevice(Direction::Playback))
    );
    assert!(phone.done().is_empty());
    // Only by the user.
    assert!(router.enter_playback(&specific("earpiece")).is_ok());
}

#[test]
fn a_device_is_found_again_by_its_kind_and_its_name() {
    let (router, phone) = router(phone_with(
        &[
            device(3, CallDeviceKind::Bluetooth, " Buds "),
            device(4, CallDeviceKind::Bluetooth, ""),
            device(5, CallDeviceKind::Usb, "Audio"),
        ],
        None,
    ));
    let list = router.devices(Direction::Playback).expect("the devices");
    let shown: Vec<(&str, &str)> = list
        .devices
        .iter()
        .map(|device| (device.id.0.as_str(), device.name.as_str()))
        .collect();
    assert_eq!(
        shown,
        [
            // The name of the phone says nothing here.
            ("earpiece", "Earpiece"),
            ("speaker", "Speaker"),
            ("bluetooth:Buds", "Buds"),
            ("bluetooth", "Bluetooth headset"),
            ("usb:Audio", "Audio"),
        ]
    );
    assert_eq!(
        list.default,
        Some(super::super::DeviceId::new("bluetooth:Buds"))
    );

    // Connected again it has another number and is the same device.
    let buds = device(12, CallDeviceKind::Bluetooth, "Buds");
    phone.phone().devices = phone_with(&[buds], None);
    let again = router.devices(Direction::Playback).expect("the devices");
    assert_eq!(again.default, list.default);
}

#[test]
fn two_devices_that_cannot_be_told_apart_are_one_entry() {
    let pair = [
        device(3, CallDeviceKind::Bluetooth, "Buds"),
        device(4, CallDeviceKind::Bluetooth, "Buds"),
    ];
    let (router, _) = router(phone_with(&pair, None));
    let list = router.devices(Direction::Playback).expect("the devices");
    assert_eq!(list.devices.len(), 3);
}

#[test]
fn the_call_lasts_from_the_first_stream_to_the_last() {
    let (mut router, phone) = router(phone_with(&[], None));
    let (microphone, capture) = router
        .enter_capture(&DeviceChoice::Default)
        .expect("the microphone");
    assert_eq!(microphone.name, "Microphone");
    // The microphone opens first, and already where playback will be.
    assert_eq!(phone.done(), ["begin", "speaker"]);

    let (device, playback) = router
        .enter_playback(&specific("earpiece"))
        .expect("the earpiece");
    assert_eq!(device.name, "Earpiece");
    assert_eq!(phone.done(), ["earpiece"]);

    drop(playback);
    assert!(phone.done().is_empty(), "the microphone is still open");
    let (_, playback) = router
        .enter_playback(&DeviceChoice::Default)
        .expect("the speaker");
    drop(capture);
    assert_eq!(phone.done(), ["speaker"], "the speaker is still open");
    drop(playback);
    assert!(phone.done().is_empty(), "a stream may open again");
    drop(router);
    assert_eq!(phone.done(), ["end"]);
}

#[test]
fn the_only_stream_closes_and_opens_again_within_one_call() {
    // Longer than a machine under load stalls between a close and an open.
    let linger = Duration::from_millis(250);
    let (mut router, phone) = lingering(phone_with(&[], None), linger);
    let mut open = || {
        let entered = router.enter_playback(&DeviceChoice::Default);
        entered.expect("the speaker").1
    };
    let mut playback = open();
    for _ in 0..5 {
        drop(playback);
        playback = open();
    }
    // The ends that were called off do not come late.
    std::thread::sleep(linger * 2);
    let speakers = ["speaker"; 6];
    assert_eq!(phone.done(), [&["begin"], &speakers[..]].concat());

    // Closed for good it ends the call, once.
    drop(playback);
    assert_eq!(phone.done_with_the_end(), ["end"]);
    drop(router);
    assert!(phone.done().is_empty());
}

#[test]
fn a_stream_that_outlives_the_router_ends_the_call_at_once() {
    let (mut router, phone) = router(phone_with(&[], None));
    let playback = router
        .enter_playback(&DeviceChoice::Default)
        .expect("opens");
    drop(router);
    assert_eq!(phone.done(), ["begin", "speaker"]);
    drop(playback);
    assert_eq!(phone.done(), ["end"]);
}

#[test]
fn a_new_call_opens_its_microphone_where_the_last_one_was() {
    let (mut router, phone) = lingering(phone_with(&[], None), SOON);
    drop(router.enter_playback(&specific("earpiece")).expect("opens"));
    assert_eq!(phone.done_with_the_end(), ["begin", "earpiece", "end"]);
    let hold = router.enter_capture(&DeviceChoice::Default).expect("opens");
    assert_eq!(phone.done(), ["begin", "earpiece"]);
    drop(hold);
}

#[test]
fn a_microphone_the_user_has_not_allowed_begins_no_call() {
    let (mut router, phone) = router(phone_with(&[], None));
    for (access, error) in [
        (MicrophoneAccess::BeingAsked, DeviceError::NotAnswered),
        (MicrophoneAccess::Refused, DeviceError::NotAllowed),
    ] {
        phone.phone().access = access;
        assert_eq!(
            router.enter_capture(&DeviceChoice::Default).err(),
            Some(error)
        );
    }
    assert!(phone.done().is_empty());
    // Allowed later, in the settings of the system.
    phone.phone().access = MicrophoneAccess::Granted;
    assert!(router.enter_capture(&DeviceChoice::Default).is_ok());
}

#[test]
fn what_is_not_there_is_not_opened() {
    let (mut router, phone) = router(phone_with(&[], None));
    for choice in [specific("bluetooth:Buds"), specific("microphone")] {
        assert!(matches!(
            router.enter_playback(&choice),
            Err(DeviceError::NotFound(_))
        ));
    }
    assert!(matches!(
        router.enter_capture(&specific("speaker")),
        Err(DeviceError::NotFound(_))
    ));
    assert!(router.enter_capture(&specific("microphone")).is_ok());
    assert_eq!(phone.done(), ["begin", "speaker"]);
}

#[test]
fn a_call_that_was_refused_is_not_ended_and_one_without_a_stream_is() {
    let (mut router, phone) = lingering(phone_with(&[], None), SOON);
    phone.phone().refuses_the_call = true;
    assert_eq!(
        router.enter_playback(&DeviceChoice::Default).err(),
        Some(refused())
    );
    assert!(phone.done().is_empty());

    phone.phone().refuses_the_call = false;
    phone.phone().refuses_the_route = true;
    assert_eq!(
        router.enter_playback(&DeviceChoice::Default).err(),
        Some(refused())
    );
    assert_eq!(phone.done_with_the_end(), ["begin", "end"]);
    // The microphone is of use on any route.
    let hold = router.enter_capture(&DeviceChoice::Default).expect("opens");
    assert_eq!(phone.done(), ["begin"]);
    drop(hold);
}
