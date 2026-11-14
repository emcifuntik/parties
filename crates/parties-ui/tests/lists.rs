//! Headless tests of the lists behind the fields of Settings.

mod common;

use common::{Harness, close};
use lurq::app::events::MouseButton;
use parties_ui::{
    Command,
    model::{ListField, OpenList, SettingsPage, ShellState},
};

fn open(shell: &Harness) -> Option<OpenList> {
    shell.model.snapshot().open_list
}

/// The value the field `field` shows.
fn value(state: &ShellState, field: ListField) -> &str {
    match field {
        ListField::InputDevice => &state.voice.input_device,
        ListField::OutputDevice => &state.voice.output_device,
        ListField::Camera => &state.video.camera,
        ListField::CameraResolution => &state.video.camera_resolution,
        ListField::CameraFrameRate => &state.video.camera_frame_rate,
        ListField::ShareResolution => &state.video.share_resolution,
        ListField::ShareFrameRate => &state.video.share_frame_rate,
        ListField::NotificationSound => &state.app.notification_sound,
        ListField::Language => &state.app.language,
    }
}

#[test]
fn a_press_on_a_field_hangs_its_list_under_it() {
    let mut shell = Harness::settings(SettingsPage::VoiceAndAudio);
    assert!(!shell.exists("list-popup"));
    shell.click("voice-input-device");

    let list = open(&shell).expect("the list of microphones");
    assert_eq!(list.field, ListField::InputDevice);
    assert_eq!(list.options.len(), 4);
    let selected: Vec<_> = list
        .options
        .iter()
        .filter(|option| option.selected)
        .map(|option| option.label.as_str())
        .collect();
    assert_eq!(selected, ["Microphone (fifine SC3)"]);

    // As wide as the field, 4 px under it, a row for each choice.
    let field = shell.bounds("voice-input-device");
    let popup = shell.bounds("list-popup");
    assert!(close(popup.0, field.0), "{} is not {}", popup.0, field.0);
    assert!(close(popup.2, field.2), "{} is not {}", popup.2, field.2);
    assert!(close(popup.1, field.1 + field.3 + 4.0));
    assert!(close(popup.3, 4.0 * 32.0 + 12.0));
    for index in 0..4 {
        let row = shell.bounds(&format!("list-option-{index}"));
        assert!(close(row.1, popup.1 + 6.0 + index as f32 * 32.0));
        assert_eq!(
            shell.has_class(&format!("list-option-{index}"), "selected"),
            index == 1
        );
    }
    assert_eq!(shell.text("list-option-0-label"), "Default device");
}

#[test]
fn a_choice_becomes_the_value_of_the_field() {
    let mut shell = Harness::settings(SettingsPage::VoiceAndAudio);
    shell.click("voice-output-device");
    assert_eq!(
        open(&shell).map(|list| list.field),
        Some(ListField::OutputDevice)
    );
    shell.click("list-option-2");

    let state = shell.model.snapshot();
    assert_eq!(state.open_list, None);
    assert_eq!(state.voice.output_device, "Headphones (Arctis Nova 7)");
    // The other field keeps its value.
    assert_eq!(state.voice.input_device, "Microphone (fifine SC3)");

    // The next time the list opens, the new value is the marked one.
    shell.click("voice-output-device");
    let list = open(&shell).expect("the list again");
    assert!(list.options[2].selected && !list.options[1].selected);
}

#[test]
fn a_press_elsewhere_closes_the_list_and_chooses_nothing() {
    let mut shell = Harness::settings(SettingsPage::VoiceAndAudio);
    let before = shell.model.snapshot().voice;
    shell.click("voice-input-device");
    assert!(open(&shell).is_some());

    shell.tree.mouse_down(700.0, 860.0, MouseButton::Left);
    shell.tree.mouse_up(700.0, 860.0, MouseButton::Left);
    shell.pass();
    assert_eq!(open(&shell), None);
    assert_eq!(shell.model.snapshot().voice, before);

    // A choice that is not on the list chooses nothing either.
    shell.click("voice-input-device");
    shell.model.dispatch(Command::ChooseListOption(40));
    assert_eq!(open(&shell), None);
    assert_eq!(shell.model.snapshot().voice, before);
}

#[test]
fn one_list_is_open_at_a_time() {
    let mut shell = Harness::settings(SettingsPage::VoiceAndAudio);
    shell
        .model
        .dispatch(Command::OpenList(ListField::InputDevice));
    shell
        .model
        .dispatch(Command::OpenList(ListField::OutputDevice));
    shell.pass();
    assert_eq!(
        open(&shell).map(|list| list.field),
        Some(ListField::OutputDevice)
    );
    // Under this field the window has no room for the list: it hangs
    // above it instead, the same 4 px away.
    let field = shell.bounds("voice-output-device");
    let popup = shell.bounds("list-popup");
    assert!(field.1 + field.3 + 4.0 + popup.3 > common::HEIGHT as f32);
    assert!(close(popup.0, field.0));
    assert!(close(popup.1 + popup.3 + 4.0, field.1));

    // A list closes with the menus.
    shell.model.dispatch(Command::CloseMenus);
    assert_eq!(open(&shell), None);
}

#[test]
fn every_field_lists_its_value_among_its_choices() {
    let shell = Harness::settings(SettingsPage::VoiceAndAudio);
    for field in ListField::ALL {
        shell.model.dispatch(Command::OpenList(field));
        let state = shell.model.snapshot();
        let list = state.open_list.clone().expect("a list for every field");
        assert_eq!(list.field, field);
        let marked: Vec<_> = list
            .options
            .iter()
            .filter(|option| option.selected)
            .collect();
        assert_eq!(marked.len(), 1, "{field:?} marks one choice");
        assert_eq!(marked[0].label, value(&state, field), "{field:?}");

        // The last choice of the list becomes the value.
        let last = list.options.len() - 1;
        shell.model.dispatch(Command::ChooseListOption(last));
        let state = shell.model.snapshot();
        assert_eq!(value(&state, field), list.options[last].label, "{field:?}");
    }
}

#[test]
fn the_fields_of_the_other_pages_open_their_lists() {
    for (page, fields) in [
        (
            SettingsPage::VideoAndSharing,
            vec![
                ("video-camera", ListField::Camera),
                ("video-camera-resolution", ListField::CameraResolution),
                ("video-camera-frame-rate", ListField::CameraFrameRate),
                ("video-share-resolution", ListField::ShareResolution),
                ("video-share-frame-rate", ListField::ShareFrameRate),
            ],
        ),
        (
            SettingsPage::AppAndNotifications,
            vec![
                ("app-sound", ListField::NotificationSound),
                ("app-language", ListField::Language),
            ],
        ),
    ] {
        for (id, field) in fields {
            let mut shell = Harness::settings(page);
            shell.click(id);
            assert_eq!(open(&shell).map(|list| list.field), Some(field), "{id}");
            let anchor = shell.bounds(id);
            let popup = shell.bounds("list-popup");
            assert!(close(popup.2, anchor.2), "{id}: as wide as its field");
            assert!(close(popup.0, anchor.0), "{id}: under its field");
        }
    }
}
