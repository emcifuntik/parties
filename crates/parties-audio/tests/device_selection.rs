//! `tests/audio_device_selection_model_test.cpp`: choosing a device in the
//! settings page.
//!
//! The C++ test builds a document of the UI toolkit with two selection
//! boxes bound to the lobby model, changes both from the first entry to
//! the second, and checks that the application was told the new index
//! (not the one before) and that the model holds it. The logic it pins is
//! in [`DeviceSelection`]; the toolkit is not needed to test it.
//!
//! Its one function is `main`. The tests after it drive the same model
//! against a device manager, which the C++ test did not reach.

use parties_audio::device::manager::{DeviceManager, Switch};
use parties_audio::device::selection::{DeviceSelection, SavedDevice};
use parties_audio::device::virtual_device::VirtualBackend;
use parties_audio::device::{
    AudioBackend, DeviceChoice, DeviceId, DeviceInfo, DeviceList, Direction,
};

fn list(devices: &[(&str, &str)]) -> DeviceList {
    DeviceList {
        devices: devices
            .iter()
            .map(|(id, name)| DeviceInfo::new(*id, *name))
            .collect(),
        default: devices.first().map(|(id, _)| DeviceId::new(*id)),
    }
}

/// `main`: both boxes start on entry 0 and are set to entry 1. The
/// request each change produces carries entry 1 ("capture callback
/// received a stale selection"), and the model holds entry 1 ("capture
/// model value was not updated"). The same for playback.
#[test]
fn main_a_change_of_the_selection_is_not_stale() {
    let mut capture = DeviceSelection::new();
    let mut playback = DeviceSelection::new();
    // model.capture_devices = {{"Virtual Cable", 0}, {"Microphone", 1}}
    capture.set_devices(list(&[
        ("cable-in", "Virtual Cable"),
        ("mic", "Microphone"),
    ]));
    // model.playback_devices = {{"Virtual Cable", 0}, {"Speakers", 1}}
    playback.set_devices(list(&[
        ("cable-out", "Virtual Cable"),
        ("speakers", "Speakers"),
    ]));
    // model.selected_capture = 0; model.selected_playback = 0
    capture.select(0).expect("entry 0 exists");
    playback.select(0).expect("entry 0 exists");
    assert_eq!(capture.selected_index(), Some(0));
    assert_eq!(playback.selected_index(), Some(0));

    // capture->SetValue("1"); playback->SetValue("1")
    let capture_request = capture.select(1).expect("entry 1 exists");
    let playback_request = playback.select(1).expect("entry 1 exists");

    assert_eq!(
        capture_request.choice,
        DeviceChoice::Specific(DeviceId::new("mic")),
        "capture callback received a stale selection"
    );
    assert_eq!(
        capture.selected_index(),
        Some(1),
        "capture model value was not updated"
    );
    assert_eq!(
        playback_request.choice,
        DeviceChoice::Specific(DeviceId::new("speakers")),
        "playback callback received a stale selection"
    );
    assert_eq!(
        playback.selected_index(),
        Some(1),
        "playback model value was not updated"
    );
    // What the request leaves behind is the entry from before.
    assert_eq!(
        capture_request.previous,
        DeviceChoice::Specific(DeviceId::new("cable-in"))
    );
}

fn backend_with(capture: &DeviceList, playback: &DeviceList) -> VirtualBackend {
    let backend = VirtualBackend::null();
    backend.set_devices(Direction::Capture, capture.clone());
    backend.set_devices(Direction::Playback, playback.clone());
    backend
}

/// `AppCore::on_select_capture`: the model asks, the engine opens, the
/// choice is saved; and when the engine cannot open the device, the model
/// goes back to what the engine uses.
#[test]
fn a_choice_goes_through_the_engine_and_comes_back_when_it_fails() {
    let devices = list(&[("cable-in", "Virtual Cable"), ("mic", "Microphone")]);
    let backend = backend_with(&devices, &list(&[("out", "Speakers")]));
    let mut manager = DeviceManager::new(backend.clone());
    let mut selection = DeviceSelection::new();
    selection.set_devices(backend.devices(Direction::Capture).expect("list"));
    assert!(manager.switch_capture(DeviceChoice::Default).applied());

    // The microphone opens: the choice stands and is saved.
    let request = selection.select(1).expect("the microphone");
    let switched = manager.switch_capture(request.choice.clone());
    assert!(matches!(switched, Switch::Switched(_)));
    assert_eq!(
        selection.settle(&request, switched.applied()),
        Some(Some(SavedDevice {
            id: Some(DeviceId::new("mic")),
            name: "Microphone".into(),
        }))
    );
    assert_eq!(
        manager
            .device(Direction::Capture)
            .map(|device| device.name.as_str()),
        Some("Microphone")
    );

    // The cable refuses: the engine reopens the microphone and the model
    // shows the microphone again.
    backend.set_failing(&DeviceId::new("cable-in"), true);
    let request = selection.select(0).expect("the cable");
    assert_eq!(selection.selected_index(), Some(0));
    let switched = manager.switch_capture(request.choice.clone());
    assert!(matches!(switched, Switch::Restored { .. }));
    assert_eq!(selection.settle(&request, switched.applied()), None);
    assert_eq!(selection.selected_index(), Some(1));
    assert_eq!(
        manager
            .device(Direction::Capture)
            .map(|device| device.name.as_str()),
        Some("Microphone")
    );
}

/// `AppCore` at start: a saved device that is present is selected and
/// opened; one that is absent leaves the system default in use.
#[test]
fn a_saved_choice_is_restored_at_start() {
    let devices = list(&[("out", "Speakers"), ("headset", "Headset")]);
    let backend = backend_with(&list(&[("mic", "Microphone")]), &devices);
    let mut manager = DeviceManager::new(backend.clone());
    let mut selection = DeviceSelection::new();
    selection.set_devices(backend.devices(Direction::Playback).expect("list"));
    assert!(manager.switch_playback(DeviceChoice::Default).applied());
    assert_eq!(selection.selected_index(), Some(0));

    // The C++ client saved the name only.
    let saved = SavedDevice {
        id: None,
        name: "Headset".into(),
    };
    let request = selection.restore(&saved).expect("the headset is there");
    let switched = manager.switch_playback(request.choice.clone());
    assert!(selection.settle(&request, switched.applied()).is_some());
    assert_eq!(selection.selected_index(), Some(1));
    assert_eq!(
        manager
            .device(Direction::Playback)
            .map(|device| device.name.as_str()),
        Some("Headset")
    );

    let absent = SavedDevice {
        id: Some(DeviceId::new("usb-dac")),
        name: "USB DAC".into(),
    };
    let mut fresh = DeviceSelection::new();
    fresh.set_devices(backend.devices(Direction::Playback).expect("list"));
    assert_eq!(fresh.restore(&absent), None);
    assert_eq!(fresh.choice(), &DeviceChoice::Default);
}

/// Not in the C++, which read its device list once: a chosen device that
/// is unplugged falls back to the default, in the model and in the
/// engine.
#[test]
fn an_unplugged_device_falls_back_to_the_default() {
    let devices = list(&[("mic", "Microphone"), ("headset", "Headset")]);
    let backend = backend_with(&devices, &list(&[("out", "Speakers")]));
    let mut manager = DeviceManager::new(backend.clone());
    let mut selection = DeviceSelection::new();
    selection.set_devices(devices);
    let request = selection.select(1).expect("the headset");
    assert!(manager.switch_capture(request.choice.clone()).applied());
    let mut notices = Vec::new();
    manager.poll(&mut notices);
    assert!(notices.is_empty());

    backend.set_devices(Direction::Capture, list(&[("mic", "Microphone")]));
    manager.poll(&mut notices);
    assert_eq!(notices.len(), 2, "{notices:?}");

    let lost = selection.set_devices(backend.devices(Direction::Capture).expect("list"));
    assert_eq!(lost, Some(DeviceInfo::new("headset", "Headset")));
    assert_eq!(selection.choice(), &DeviceChoice::Default);
    manager.close(Direction::Capture);
    assert!(manager.switch_capture(selection.choice().clone()).applied());
    assert_eq!(
        manager
            .device(Direction::Capture)
            .map(|device| device.name.as_str()),
        Some("Microphone")
    );
}
