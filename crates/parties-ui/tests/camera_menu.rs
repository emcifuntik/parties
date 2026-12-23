//! Headless tests of the camera menu: the "Camera" row of the Stream menu
//! opens it, it lists the cameras of the machine, starts the one that is
//! chosen, and says so when there is none. A camera is a stream of its
//! own: it is not in "Share your screen", and it runs next to a screen.

mod common;

use common::{Harness, close};
use lurq::app::events::MouseButton;
use parties_ui::{
    Command,
    fixtures::{self, Pictures},
    model::{CameraMenu, ListField, StreamSource, VoiceBlockMenu},
};

fn menu(shell: &Harness) -> Option<CameraMenu> {
    shell.model.snapshot().camera_menu
}

/// The room of the fixture with the camera menu in the state `change`
/// leaves it in.
fn with_menu(change: impl FnOnce(&mut CameraMenu)) -> Harness {
    let mut state = fixtures::glass_camera_menu(&Pictures::none());
    change(state.camera_menu.as_mut().expect("the menu is open"));
    Harness::with(state)
}

#[test]
fn the_camera_row_opens_a_menu_of_its_own_and_not_the_share_dialog() {
    let mut shell = Harness::room();
    shell.click("stream-button");
    shell.click("stream-camera");
    let state = shell.model.snapshot();
    // The menu takes the place of the Stream menu, and nothing is on yet.
    assert_eq!(state.open_menu, None);
    assert_eq!(state.share, None);
    assert!(!shell.exists("share-dialog"));
    assert!(!state.me.streams.is_live(StreamSource::Camera));
    let opened = state.camera_menu.expect("the camera menu is open");
    assert_eq!(opened.room, "General");

    // A small dialog in the middle of the window, with what it is for.
    let (x, _, width, height) = shell.bounds("camera-menu");
    assert_eq!(width, 440.0);
    assert!(close(x, (common::WIDTH as f32 - width) / 2.0));
    assert!(height < 400.0, "a small dialog: {height}");
    assert_eq!(shell.text("camera-title"), "Turn on your camera");
    assert_eq!(
        shell.text("camera-room"),
        "Everyone in General will see it."
    );
}

#[test]
fn the_menu_lists_the_cameras_with_the_one_used_last_chosen() {
    let mut shell = Harness::with(fixtures::glass_camera_menu(&Pictures::none()));
    let listed = menu(&shell).expect("the menu");
    assert_eq!(
        listed
            .cameras
            .iter()
            .map(|camera| (camera.id, camera.name.as_str()))
            .collect::<Vec<_>>(),
        [(1, "Logitech C920 HD Pro"), (2, "OBS Virtual Camera")]
    );
    // The camera of the Video and sharing page is the one chosen.
    assert_eq!(shell.model.snapshot().video.camera, "Logitech C920 HD Pro");
    assert_eq!(listed.selected, Some(1));
    assert!(shell.has_class("camera-1", "current"));
    assert!(!shell.has_class("camera-2", "current"));
    assert_eq!(shell.text("camera-1-name"), "Logitech C920 HD Pro");
    assert_eq!(shell.text("camera-2-name"), "OBS Virtual Camera");

    // One row under the other, inside the dialog, and above the formats
    // and the buttons.
    let dialog = shell.bounds("camera-menu");
    let (first, second) = (shell.bounds("camera-1"), shell.bounds("camera-2"));
    assert!(close(first.0, dialog.0 + 24.0) && close(first.2, dialog.2 - 48.0));
    assert!(close(second.1, first.1 + first.3 + 6.0));
    let resolution = shell.bounds("camera-resolution");
    let rate = shell.bounds("camera-frame-rate");
    assert!(resolution.1 > second.1 + second.3);
    assert!(close(resolution.1, rate.1) && rate.0 > resolution.0 + resolution.2);
    let start = shell.bounds("camera-start");
    assert!(start.1 > resolution.1 + resolution.3);
    assert!(close(start.1 + start.3, dialog.1 + dialog.3 - 24.0));
    assert!(close(start.0 + start.2, dialog.0 + dialog.2 - 24.0));

    // A press chooses a camera; a number the menu does not list chooses
    // nothing.
    shell.click("camera-2");
    assert_eq!(menu(&shell).unwrap().selected, Some(2));
    assert!(shell.has_class("camera-2", "current"));
    assert!(!shell.has_class("camera-1", "current"));
    shell.model.dispatch(Command::SelectCamera(77));
    assert_eq!(menu(&shell).unwrap().selected, Some(2));
}

#[test]
fn start_turns_the_chosen_camera_on_and_the_same_row_stops_it() {
    let mut shell = Harness::room();
    shell.click("stream-button");
    shell.click("stream-camera");
    shell.click("camera-2");
    shell.click("camera-start");
    let state = shell.model.snapshot();
    assert_eq!(state.camera_menu, None);
    assert!(!shell.exists("camera-menu"));
    assert!(state.me.streams.is_live(StreamSource::Camera));
    assert!(!state.me.streams.is_live(StreamSource::Screen));
    // The choice is remembered where the Video and sharing page keeps a
    // camera: the menu opens on it the next time.
    assert_eq!(state.video.camera, "OBS Virtual Camera");

    // While the camera is live the same row stops it, without asking.
    shell.click("stream-button");
    assert_eq!(
        shell.model.snapshot().open_menu,
        Some(VoiceBlockMenu::Stream)
    );
    assert!(shell.has_class("stream-camera", "live"));
    shell.click("stream-camera");
    let state = shell.model.snapshot();
    assert!(!state.me.streams.is_live(StreamSource::Camera));
    assert_eq!(state.camera_menu, None);
    assert!(!shell.has_class("stream-camera", "live"));

    // And the next time the menu opens on the camera that was used.
    shell.click("stream-camera");
    assert_eq!(menu(&shell).and_then(|menu| menu.selected), Some(2));
    assert!(shell.has_class("camera-2", "current"));
}

#[test]
fn a_screen_and_a_camera_are_live_together() {
    let mut shell = Harness::room();
    // The screen first, through its dialog.
    shell.click("stream-button");
    shell.click("stream-screen");
    shell.click("share-start");
    assert!(
        shell
            .model
            .snapshot()
            .me
            .streams
            .is_live(StreamSource::Screen)
    );
    // Then the camera, through its menu: the screen goes on.
    shell.click("stream-button");
    shell.click("stream-camera");
    assert!(shell.exists("camera-menu") && !shell.exists("share-dialog"));
    shell.click("camera-start");
    let streams = shell.model.snapshot().me.streams;
    assert!(streams.is_live(StreamSource::Screen) && streams.is_live(StreamSource::Camera));
    assert_eq!(streams.live_count(), 2);

    // Each row stops its own stream and leaves the other.
    shell.click("stream-button");
    assert!(shell.has_class("stream-screen", "live"));
    assert!(shell.has_class("stream-camera", "live"));
    shell.click("stream-screen");
    let streams = shell.model.snapshot().me.streams;
    assert!(!streams.is_live(StreamSource::Screen) && streams.is_live(StreamSource::Camera));
}

#[test]
fn a_machine_without_a_camera_says_so_and_offers_no_start() {
    let mut shell = with_menu(|menu| {
        menu.cameras.clear();
        menu.selected = None;
    });
    assert_eq!(
        shell.text("camera-empty-line"),
        "No camera found on this computer"
    );
    assert_eq!(
        shell.text("camera-empty-hint"),
        "Connect one, then look again."
    );
    // Nothing to start, and no format to choose for nothing.
    assert!(!shell.exists("camera-start"));
    assert!(!shell.exists("camera-resolution") && !shell.exists("camera-frame-rate"));
    assert!(!shell.exists("camera-list"));
    // The dialog is as small as what it holds, and its one button ends it.
    let with_cameras = Harness::with(fixtures::glass_camera_menu(&Pictures::none()))
        .bounds("camera-menu")
        .3;
    let dialog = shell.bounds("camera-menu");
    assert!(dialog.3 < with_cameras);
    let cancel = shell.bounds("camera-cancel");
    assert!(close(cancel.1 + cancel.3, dialog.1 + dialog.3 - 24.0));
    assert!(close(cancel.0 + cancel.2, dialog.0 + dialog.2 - 24.0));

    // The command starts nothing either, and the menu stays to say why.
    shell.model.dispatch(Command::StartCamera);
    shell.pass();
    let state = shell.model.snapshot();
    assert!(state.camera_menu.is_some());
    assert_eq!(state.me.streams.live_count(), 0);

    shell.click("camera-cancel");
    assert_eq!(menu(&shell), None);
    assert!(!shell.exists("camera-menu"));
}

#[test]
fn the_menu_says_that_it_is_looking_until_the_machine_has_answered() {
    let mut shell = with_menu(|menu| {
        menu.cameras.clear();
        menu.selected = None;
        menu.looking = true;
    });
    assert_eq!(shell.text("camera-empty-line"), "Looking for cameras");
    assert!(!shell.exists("camera-empty-hint"));
    assert!(!shell.exists("camera-start"));
}

#[test]
fn the_formats_are_the_ones_of_the_video_and_sharing_page() {
    let mut shell = Harness::with(fixtures::glass_camera_menu(&Pictures::none()));
    let page = shell.model.snapshot().video;
    let opened = menu(&shell).expect("the menu");
    assert_eq!(opened.resolution, page.camera_resolution);
    assert_eq!(opened.frame_rate, page.camera_frame_rate);

    // Each opens its list under itself, and a choice is the page's.
    shell.click("camera-resolution");
    let list = shell.model.snapshot().open_list.expect("the list");
    assert_eq!(list.field, ListField::MenuCameraResolution);
    assert!(shell.exists("list-popup"));
    let other = list
        .options
        .iter()
        .position(|option| !option.selected)
        .expect("another resolution");
    let label = list.options[other].label.clone();
    shell.click(&format!("list-option-{other}"));
    let state = shell.model.snapshot();
    assert_eq!(state.open_list, None);
    assert_eq!(state.video.camera_resolution, label);
    assert_eq!(
        state.camera_menu.as_ref().map(|menu| &menu.resolution),
        Some(&label)
    );

    shell.click("camera-frame-rate");
    let list = shell.model.snapshot().open_list.expect("the list");
    assert_eq!(list.field, ListField::MenuCameraFrameRate);
    shell.model.dispatch(Command::ChooseListOption(0));
    shell.pass();
    let state = shell.model.snapshot();
    assert_eq!(state.video.camera_frame_rate, list.options[0].label);
    assert_eq!(
        state.camera_menu.map(|menu| menu.frame_rate),
        Some(list.options[0].label.clone())
    );

    // Without the menu its lists have nothing to hang from.
    shell.model.dispatch(Command::CloseCameraMenu);
    shell
        .model
        .dispatch(Command::OpenList(ListField::MenuCameraResolution));
    assert_eq!(shell.model.snapshot().open_list, None);
}

#[test]
fn the_menu_closes_without_a_camera_and_leaves_with_the_room() {
    let mut shell = Harness::with(fixtures::glass_camera_menu(&Pictures::none()));
    // A press beside the dialog is the way out.
    shell.tree.mouse_move(200.0, 500.0);
    shell.tree.mouse_down(200.0, 500.0, MouseButton::Left);
    shell.tree.mouse_up(200.0, 500.0, MouseButton::Left);
    shell.pass();
    assert_eq!(menu(&shell), None);
    assert_eq!(shell.model.snapshot().me.streams.live_count(), 0);

    // Outside a voice room there is nothing to turn a camera on for.
    shell
        .model
        .dispatch(Command::ChooseShare(StreamSource::Camera));
    assert!(menu(&shell).is_some());
    shell.model.dispatch(Command::LeaveRoom);
    assert_eq!(menu(&shell), None);
    shell
        .model
        .dispatch(Command::ChooseShare(StreamSource::Camera));
    assert_eq!(menu(&shell), None);
}
